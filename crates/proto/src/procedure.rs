//! An event's set procedure (`Ruleset::procedure`): the definition types from
//! `bracket::procedure`, and the presets built from a ruleset.

pub use bracket::procedure::{
    strike_pattern, Agreements, Clause, FirstMover, OnTimeout, PerBestOf, PoolRef, Pools,
    Procedure, Step, Timers, Who, ONLINE_STAGES,
};

use crate::Ruleset;

/// The starters of current major rulesets, in the order a strike screen lists them:
/// Battlefield, Yoshi's Story, Dream Land, Final Destination, Fountain of Dreams.
pub const STANDARD_STARTERS: [u16; 5] = [31, 8, 28, 32, 2];

/// The preset names [`preset`] knows.
pub const PRESETS: [&str; 3] = ["melee-standard", "melee-strikes-first", "ladder-random"];

/// A preset built from `r`'s stages:
/// - `melee-standard`: game 1 blind characters, a coin toss, strikes 1-2-1 over the starters;
///   later games the previous winner bans (1 in a best of 3, 0 in a best of 5, or
///   `stage_bans`), the loser picks under the stage clause (any stage they won on), then the
///   winner declares a character, then the loser;
/// - `melee-strikes-first`: as `melee-standard`, with game 1's strikes before the characters;
/// - `ladder-random`: a random legal stage every game, nothing to declare.
///
/// The starters are `r.starter_stages`, or the standard five that are legal (all legal stages
/// when none is); the counterpicks are the other legal stages.
pub fn preset(name: &str, r: &Ruleset) -> Option<Procedure> {
    let legal = bracket::procedure::dedup(&r.legal_stages);
    let mut starters: Vec<u16> = if r.starter_stages.is_empty() {
        STANDARD_STARTERS
            .iter()
            .copied()
            .filter(|s| legal.contains(s))
            .collect()
    } else {
        bracket::procedure::dedup(&r.starter_stages)
    };
    if starters.is_empty() {
        starters = legal.clone();
    }
    let counterpicks: Vec<u16> = legal
        .iter()
        .copied()
        .filter(|s| !starters.contains(s))
        .collect();
    let all = starters.len() + counterpicks.len();
    let fit = |n: u8| n.min(u8::try_from(all.saturating_sub(1)).unwrap_or(u8::MAX));
    let bans = match r.stage_bans {
        Some(n) => PerBestOf {
            bo3: fit(n),
            bo5: fit(n),
        },
        None => PerBestOf {
            bo3: fit(1),
            bo5: 0,
        },
    };
    let strike = Step::Strike {
        pool: PoolRef::Starters,
        pattern: strike_pattern(starters.len()),
        first: Who::FirstMover,
    };
    let blind = Step::Character {
        who: Who::Both,
        blind: true,
    };
    let later = vec![
        Step::Ban {
            who: Who::PrevWinner,
            pool: PoolRef::All,
            count: bans,
        },
        Step::Pick {
            who: Who::PrevLoser,
            pool: PoolRef::All,
            clause: Clause::AnyWon,
        },
        Step::Character {
            who: Who::PrevWinner,
            blind: false,
        },
        Step::Character {
            who: Who::PrevLoser,
            blind: false,
        },
    ];
    let standard = |game1: Vec<Step>| Procedure {
        preset: name.to_string(),
        version: 1,
        pools: Pools {
            starters: starters.clone(),
            counterpicks: counterpicks.clone(),
        },
        first_mover: FirstMover::Coin,
        game1,
        later: later.clone(),
        agreements: Agreements {
            stage: true,
            waive_clause: true,
        },
        timers: Timers::default(),
        on_timeout: OnTimeout::Random,
    };
    match name {
        "melee-standard" => Some(standard(vec![blind, strike])),
        "melee-strikes-first" => Some(standard(vec![strike, blind])),
        "ladder-random" => {
            let random = Step::RandomStage {
                pool: PoolRef::All,
                avoid_repeat: false,
            };
            Some(Procedure {
                preset: name.to_string(),
                version: 1,
                pools: Pools {
                    starters: legal.clone(),
                    counterpicks: vec![],
                },
                first_mover: FirstMover::Slot0,
                game1: vec![random.clone()],
                later: vec![random],
                agreements: Agreements::default(),
                timers: Timers::default(),
                on_timeout: OnTimeout::Random,
            })
        }
        _ => None,
    }
}

/// Checks `p` against `r` (see [`Procedure::validate`]): its pools inside `legal_stages`, and
/// inside the online six when the set is played over Slippi Direct (`direct`).
pub fn validate(p: &Procedure, r: &Ruleset, direct: bool) -> Result<(), String> {
    p.validate(&r.legal_stages, direct)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The proposal's JSON (scratch/bracket-procedure-proposal.md §1).
    pub const PROPOSAL: &str = r#"{
      "preset": "melee-standard", "version": 1,
      "pools": {"starters": [31, 8, 28, 32, 2], "counterpicks": [3]},
      "first_mover": "coin",
      "game1": [
        {"step": "character", "who": "both", "blind": true},
        {"step": "strike", "pool": "starters", "pattern": [1, 2, 1], "first": "first_mover"}
      ],
      "later": [
        {"step": "ban", "who": "prev_winner", "pool": "all", "count": {"bo3": 1, "bo5": 0}},
        {"step": "pick", "who": "prev_loser", "pool": "all", "clause": "any_won"},
        {"step": "character", "who": "prev_winner"},
        {"step": "character", "who": "prev_loser"}
      ],
      "agreements": {"stage": true, "waive_clause": true},
      "timers": {"move": 20, "character": 60, "rejoin": 120},
      "on_timeout": "random"
    }"#;

    #[test]
    fn proposal_json_round_trips_and_is_the_default_preset() {
        let p: Procedure = serde_json::from_str(PROPOSAL).unwrap();
        let back: Procedure =
            serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        assert_eq!(preset("melee-standard", &Ruleset::default()).unwrap(), p);
        assert_eq!(Ruleset::default().procedure(), p);
    }

    #[test]
    fn standard_pools_from_the_default_ruleset() {
        let p = preset("melee-standard", &Ruleset::default()).unwrap();
        assert_eq!(p.pools.starters, vec![31, 8, 28, 32, 2]);
        assert_eq!(p.pools.counterpicks, vec![3]);
        validate(&p, &Ruleset::default(), true).unwrap();
    }

    #[test]
    fn presets_are_valid_and_unknown_is_none() {
        for name in PRESETS {
            let p = preset(name, &Ruleset::default()).unwrap();
            assert_eq!(p.preset, name);
            validate(&p, &Ruleset::default(), true).unwrap();
        }
        assert!(preset("ultimate", &Ruleset::default()).is_none());
        let p = preset("melee-strikes-first", &Ruleset::default()).unwrap();
        assert!(matches!(p.game1[0], Step::Strike { .. }));
        let p = preset("ladder-random", &Ruleset::default()).unwrap();
        assert_eq!(p.pools.starters, vec![2, 3, 8, 28, 31, 32]);
        assert_eq!(p.first_mover, FirstMover::Slot0);
    }

    #[test]
    fn preset_follows_starter_stages_and_stage_bans() {
        let r = Ruleset {
            starter_stages: vec![31, 32, 8],
            stage_bans: Some(2),
            ..Ruleset::default()
        };
        let p = preset("melee-standard", &r).unwrap();
        assert_eq!(p.pools.starters, vec![31, 32, 8]);
        assert_eq!(p.pools.counterpicks, vec![2, 3, 28]);
        assert!(p.game1.contains(&Step::Strike {
            pool: PoolRef::Starters,
            pattern: vec![1, 1],
            first: Who::FirstMover
        }));
        assert!(matches!(
            p.later[0],
            Step::Ban {
                count: PerBestOf { bo3: 2, bo5: 2 },
                ..
            }
        ));
        validate(&p, &r, true).unwrap();
        // Legal stages without the standard five: every legal stage starts.
        let r = Ruleset {
            legal_stages: vec![3, 3],
            ..Ruleset::default()
        };
        let p = preset("melee-standard", &r).unwrap();
        assert_eq!(p.pools.starters, vec![3]);
        assert!(p.pools.counterpicks.is_empty());
        validate(&p, &r, true).unwrap();
    }

    #[test]
    fn validate_names_the_bad_field() {
        let r = Ruleset::default();
        let base: Procedure = serde_json::from_str(PROPOSAL).unwrap();
        let bad = |f: &dyn Fn(&mut Procedure), direct: bool, want: &str| {
            let mut p = base.clone();
            f(&mut p);
            let err = validate(&p, &r, direct).expect_err(want);
            assert!(err.starts_with(want), "{want}: {err}");
        };
        // A pool outside legal_stages.
        bad(&|p| p.pools.counterpicks = vec![99], false, "procedure.pools.counterpicks");
        // A pool outside the online six with Direct (legal here, so only `direct` refuses it).
        let wide = Ruleset {
            legal_stages: vec![2, 3, 8, 28, 31, 32, 24],
            ..Ruleset::default()
        };
        let mut p = base.clone();
        p.pools.counterpicks = vec![3, 24];
        validate(&p, &wide, false).unwrap();
        let err = validate(&p, &wide, true).unwrap_err();
        assert!(err.starts_with("procedure.pools.counterpicks"), "{err}");
        // A pattern not summing to pool - 1.
        bad(
            &|p| {
                p.game1[1] = Step::Strike {
                    pool: PoolRef::Starters,
                    pattern: vec![1, 2],
                    first: Who::FirstMover,
                }
            },
            false,
            "procedure.game1[1]",
        );
        // Bans >= the pool.
        bad(
            &|p| {
                p.later[0] = Step::Ban {
                    who: Who::PrevWinner,
                    pool: PoolRef::All,
                    count: PerBestOf { bo3: 6, bo5: 0 },
                }
            },
            false,
            "procedure.later[0]",
        );
        // Game 1 has no previous winner.
        bad(
            &|p| {
                p.game1[0] = Step::Character {
                    who: Who::PrevWinner,
                    blind: false,
                }
            },
            false,
            "procedure.game1",
        );
        // No stage-choosing step.
        bad(&|p| p.later.truncate(1), false, "procedure.later");
        // A ban after the pick, a second pick.
        bad(&|p| p.later.swap(0, 1), false, "procedure.later[1]");
        // Both strike first.
        bad(
            &|p| {
                p.game1[1] = Step::Strike {
                    pool: PoolRef::Starters,
                    pattern: vec![1, 2, 1],
                    first: Who::Both,
                }
            },
            false,
            "procedure.game1",
        );
        // A player declaring twice.
        bad(
            &|p| {
                p.later.push(Step::Character {
                    who: Who::PrevLoser,
                    blind: false,
                })
            },
            false,
            "procedure.later[4]",
        );
        bad(&|p| p.version = 0, false, "procedure.version");
        bad(&|p| p.timers.move_s = 0, false, "procedure.timers");
    }

    #[test]
    fn unknown_fields_and_steps_are_refused() {
        let with = |from: &str, to: &str| PROPOSAL.replacen(from, to, 1);
        for bad in [
            with(r#""on_timeout""#, r#""on_timeout_x": 1, "on_timeout""#),
            with(r#""blind": true"#, r#""blind": true, "bans": 2"#),
            with(r#""step": "ban""#, r#""step": "veto""#),
            with(r#""bo5": 0"#, r#""bo5": 0, "bo7": 0"#),
        ] {
            assert!(serde_json::from_str::<Procedure>(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn defaults_fill_optional_parts() {
        let p: Procedure = serde_json::from_str(
            r#"{"preset":"custom","version":1,"pools":{"starters":[31,32]},"first_mover":"slot0",
                "game1":[{"step":"strike","pool":"starters","pattern":[1],"first":"first_mover"}],
                "later":[{"step":"pick","who":"prev_loser","pool":"all"}]}"#,
        )
        .unwrap();
        assert_eq!(p.timers, Timers::default());
        assert_eq!(p.agreements, Agreements::default());
        assert!(matches!(p.later[0], Step::Pick { clause: Clause::None, .. }));
        validate(&p, &Ruleset::default(), true).unwrap();
    }
}
