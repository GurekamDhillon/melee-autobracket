//! Writes a folder of synthetic replays for trying the page (no real players, names or codes).
//!
//!     cargo run -p stats_engine --example synthetic -- <out dir> [count] [seed] [stride]
//!
//! One player, `MOON#123`, plays a year of netplay against a pool of made-up opponents. Frames
//! are sparse (every seventh), so files are a few hundred KB, like short real ones.
//!
//!     cargo run -p stats_engine --example synthetic -- <out dir> <count> <seed> models
//!
//! writes a year for the site models instead ([`year_models_each`]): every frame, with hits,
//! techs, ledge, getup and shield situations (`stats_engine::testkit::demo_game`), 1–5 minutes
//! a game; and
//!
//!     cargo run -p stats_engine --example synthetic -- <out dir> weights
//!
//! writes the synthetic site models for it (`danger.bin`, `punish.bin`, `habits_pop.json`), and
//! random ones at the shipped sizes for timing (`danger-640.bin`, `punish-128.bin`).

use replay::testkit::SlpBuilder;
use replay::PlayerKind;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
    /// Index into `weights`, chosen in proportion.
    fn pick(&mut self, weights: &[u32]) -> usize {
        let mut r = self.below(weights.iter().sum());
        for (i, &w) in weights.iter().enumerate() {
            if r < w {
                return i;
            }
            r -= w;
        }
        weights.len() - 1
    }
}

const STAGES: [u16; 6] = [31, 32, 8, 3, 2, 28];
const MINE: [u8; 4] = [2, 20, 9, 19];

#[allow(dead_code)] // the regression test includes this file for `year` and `year_models_each`
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = std::path::PathBuf::from(args.get(1).expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    if args.get(2).map(String::as_str) == Some("weights") {
        // The synthetic site models for that year: hand-made danger and punish weights and a
        // made-up habits table for every pair it plays (internal ids). Never real ones.
        std::fs::write(out.join("danger.bin"), stats_engine::testkit::demo_danger()).unwrap();
        std::fs::write(out.join("punish.bin"), stats_engine::testkit::demo_punish()).unwrap();
        let pairs: Vec<(u8, u8)> = MINE
            .iter()
            .flat_map(|&a| [9u8, 2, 20, 19, 15, 0, 12, 13].map(|b| (INTERNAL[a as usize], INTERNAL[b as usize])))
            .collect();
        std::fs::write(out.join("habits_pop.json"), stats_engine::testkit::demo_habits_pop(&pairs)).unwrap();
        // Random weights at the shipped sizes (danger mlp h=640, punish mlp h=128), for timing.
        std::fs::write(out.join("danger-640.bin"), stats_engine::testkit::site_danger_weights("mlp", 640, 9)).unwrap();
        std::fs::write(out.join("punish-128.bin"), stats_engine::testkit::site_punish_weights(128, 5)).unwrap();
        return;
    }
    let count: u32 = args.get(2).map_or(400, |s| s.parse().unwrap());
    let seed: u64 = args.get(3).map_or(7, |s| s.parse().unwrap());
    if args.get(4).map(String::as_str) == Some("models") {
        // An optional fifth argument spreads the games over that many years, ending in 2026.
        let years: u32 = args.get(5).map_or(1, |s| s.parse().unwrap());
        let mut n = 0;
        years_models_each(count, seed, years, |file| {
            std::fs::write(out.join(format!("Game_{n:05}.slp")), file).unwrap();
            n += 1;
        });
        return;
    }
    // Frames written: every `stride`-th (default 7).
    let stride: i32 = args.get(4).map_or(7, |s| s.parse().unwrap());
    for (n, file) in year(count, seed, stride).into_iter().enumerate() {
        std::fs::write(out.join(format!("Game_{n:05}.slp")), file).unwrap();
    }
}

/// `count` replays, in the order `main` names them `Game_00000.slp`, `Game_00001.slp`, ….
pub fn year(count: u32, seed: u64, stride: i32) -> Vec<Vec<u8>> {
    let mut rng = Rng(seed);
    let mut files = Vec::with_capacity(count as usize);
    let opponents: Vec<(String, String, u8)> = (0..48)
        .map(|i| {
            let tag: String = (0..4)
                .map(|k| char::from(b'A' + ((i * 7 + k * 3) % 26) as u8))
                .collect();
            (
                format!("{tag}#{}", 10 + i * 13),
                format!("Player {}", i + 1),
                [9, 2, 20, 19, 15, 0, 12, 13][i as usize % 8],
            )
        })
        .collect();
    let opp_weights: Vec<u32> = (0..opponents.len() as u32)
        .map(|i| 60 / (i + 1) + 1)
        .collect();
    // A busier spring and autumn.
    let month_weights = [6, 7, 9, 12, 10, 7, 6, 8, 11, 13, 9, 4];

    for n in 0..count {
        let year = if rng.below(10) < 8 { 2026 } else { 2025 };
        let month = rng.pick(&month_weights) + 1;
        let at = format!(
            "{year}-{month:02}-{:02}T{:02}:{:02}:{:02}Z",
            rng.below(28) + 1,
            rng.below(24),
            rng.below(60),
            rng.below(60)
        );
        let (code, name, their_char) = &opponents[rng.pick(&opp_weights)];
        let my_char = MINE[rng.pick(&[60, 22, 12, 6])];
        let me = 1 + rng.below(2) as u8;
        let them = 3 - me;
        let offline = rng.below(40) == 0;
        let last = 60 * (90 + rng.below(390) as i32);
        let mut b = SlpBuilder::new()
            .stage(STAGES[rng.pick(&[30, 22, 18, 14, 10, 6])])
            .player(me, my_char, PlayerKind::Human)
            .costume(me, [0, 0, 0, 1, 2, 3][rng.below(6) as usize])
            .costume(them, rng.below(4) as u8)
            .player(them, *their_char, PlayerKind::Human)
            .seed(rng.next())
            .start_at(&at);
        if !offline {
            b = b
                .online(me, "Moon", "MOON#123", "synthetic-uid-moon")
                .online(them, name, code, &format!("synthetic-uid-{n}"))
                .code(me, "MOON#123")
                .code(them, code);
        }
        let i_win = rng.below(100) < 58;
        let (w, l) = if i_win { (me, them) } else { (them, me) };
        let end = rng.below(100);
        let kept = 1 + rng.below(3) as u8;
        // Every stock lost, in a random order and at random times: the winner loses 4 - kept,
        // the loser all 4. Percent climbs between a player's deaths.
        let mut deaths: Vec<(i32, u8)> = Vec::new();
        let mut order: Vec<u8> = std::iter::repeat_n(w, usize::from(4 - kept))
            .chain(std::iter::repeat_n(l, 3))
            .collect();
        for i in (1..order.len()).rev() {
            order.swap(i, rng.below(i as u32 + 1) as usize);
        }
        order.push(l);
        let n_deaths = order.len() as i32;
        for (i, port) in order.into_iter().enumerate() {
            let t = (last * (i as i32 + 1)) / (n_deaths + 1) + rng.below(240) as i32 - 120;
            deaths.push((t.clamp(60, last - 1), port));
        }
        deaths.sort_unstable();
        deaths.last_mut().unwrap().0 = last;
        let state = |port: u8, f: i32| {
            let gone: Vec<i32> = deaths
                .iter()
                .filter(|d| d.1 == port && d.0 <= f)
                .map(|d| d.0)
                .collect();
            let since = gone.last().copied().unwrap_or(0);
            let pct = ((f - since).max(0) as f32 / 60.0 * 2.2).min(180.0);
            (4 - gone.len() as u8, pct)
        };
        let mut f = -123;
        while f < last {
            let (s1, p1) = state(1, f);
            let (s2, p2) = state(2, f);
            b = b.frame(f, 1, s1, p1).frame(f, 2, s2, p2);
            f += stride;
        }
        b = b
            .frame(last, w, kept, state(w, last).1)
            .frame(last, l, 0, 0.0);
        b = match end {
            0..=2 => b,                 // disconnect: no Game End
            3..=7 => b.end(7, Some(l)), // quit-out by the loser
            _ => b.end(2, None),
        };
        files.push(b.build());
    }
    files
}

/// External character id to the internal id the frames carry.
const INTERNAL: [u8; 26] = [2, 3, 1, 24, 4, 5, 6, 17, 0, 18, 16, 8, 9, 12, 10, 15, 13, 14, 19, 7, 22, 20, 21, 26, 23, 25];

/// `count` replays for the site models, one at a time to `each` (a year of them does not fit
/// in memory at once): `MOON#123` against the same made-up pool as [`year`], every frame
/// written, from [`stats_engine::testkit::demo_game`] (1–5 minutes; hits, techs, ledge, getup
/// and shield situations). Never real data.
pub fn year_models_each(count: u32, seed: u64, each: impl FnMut(Vec<u8>)) {
    years_models_each(count, seed, 1, each);
}

/// As [`year_models_each`], over `years` years ending in 2026 (1: the same games as it).
pub fn years_models_each(count: u32, seed: u64, years: u32, mut each: impl FnMut(Vec<u8>)) {
    let mut rng = Rng(seed);
    let opponents: Vec<(String, String, u8)> = (0..48)
        .map(|i| {
            let tag: String = (0..4)
                .map(|k| char::from(b'A' + ((i * 7 + k * 3) % 26) as u8))
                .collect();
            (
                format!("{tag}#{}", 10 + i * 13),
                format!("Player {}", i + 1),
                [9, 2, 20, 19, 15, 0, 12, 13][i as usize % 8],
            )
        })
        .collect();
    let opp_weights: Vec<u32> = (0..opponents.len() as u32)
        .map(|i| 60 / (i + 1) + 1)
        .collect();
    let month_weights = [6, 7, 9, 12, 10, 7, 6, 8, 11, 13, 9, 4];
    for n in 0..count {
        let month = rng.pick(&month_weights) + 1;
        let year = if years > 1 { 2027 - years + rng.below(years) } else { 2026 };
        let at = format!(
            "{year}-{month:02}-{:02}T{:02}:{:02}:{:02}Z",
            rng.below(28) + 1,
            rng.below(24),
            rng.below(60),
            rng.below(60)
        );
        let (code, name, their_char) = &opponents[rng.pick(&opp_weights)];
        let my_char = MINE[rng.pick(&[60, 22, 12, 6])];
        let me = 1 + rng.below(2) as u8;
        let them = 3 - me;
        let secs = 60 + rng.below(240);
        let frames = stats_engine::testkit::demo_game(secs as f32, n + seed as u32);
        let mut b = SlpBuilder::new()
            .stage(STAGES[rng.pick(&[30, 22, 18, 14, 10, 6])])
            .player(me, my_char, PlayerKind::Human)
            .player(them, *their_char, PlayerKind::Human)
            .seed(rng.next())
            .start_at(&at)
            .online(me, "Moon", "MOON#123", "synthetic-uid-moon")
            .online(them, name, code, &format!("synthetic-uid-{n}"))
            .code(me, "MOON#123")
            .code(them, code);
        // Side 0 is port 1.
        let chars = if me == 1 { [my_char, *their_char] } else { [*their_char, my_char] };
        for fs in &frames {
            let mut p = fs.p;
            for (s, pl) in p.iter_mut().enumerate() {
                pl.port = s as u8 + 1;
                pl.char_id = INTERNAL[chars[s] as usize];
            }
            b = b.frame_state(fs.frame, 1, p[0]).frame_state(fs.frame, 2, p[1]);
        }
        each(b.end(2, None).build());
    }
}
