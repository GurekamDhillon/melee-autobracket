//! Card packs: ladder accounts are granted packs of trading cards (`crate::cards`), open them on
//! `/packs` (or over the page they are on), and the cards go into their collection, the binder
//! on `/players`.
//!
//! Three kinds, each granted once per account and source (`pack_grants`' unique key), so every
//! grant job may run again and again:
//! - **event**: after a complete event, one per entrant whose player an account owns: the
//!   podium's cards (places 1-3) and the entrant's own card, of the season the event was in;
//! - **season**: when a season has ended, one per account rated that season: their final card
//!   (foil if earned) and the cards of the players they beat that season;
//! - **collection**: for each ISO week (Monday 00:00 UTC), one per account that finished a set
//!   that week: the cards of the players they played.
//!
//! A pack's contents are a snapshot taken at the grant (each card's account, season, rarity and
//! foil); the face is drawn when it is asked for (`/cards/{account}/{season}.png`). Opening a pack
//! marks it opened and adds its cards to the collection, once.
//!
//! Move cards (docs/superpowers/specs/2026-12-07-move-cards-design.md, part 4) are added slots
//! after the player cards (event +2, collection +3, season +5, never past [`MAX_CARDS`]): drawn
//! from the pack's pool ([`pool`]) with [`ODDS`], a rare-or-better floor and pity at
//! [`PITY_AT`] packs, by an RNG seeded with the grant's account, kind and source ([`Rng`]), so a
//! grant is reproducible. They are rolled at the grant and stored with the player cards.
//!
//! A moment card (part 5) whose figure is in goes once, as a secret slot, into its own player's
//! next pack, between the player cards and the move slots ([`moment_slot`]); it takes one of the
//! move slots when the pack would pass [`MAX_CARDS`], and counts as the pack's ultra for pity.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;

use crate::cards::{Deck, Rarity};
use crate::db::{begin_write, now_unix};
use crate::ladder::LadderConfig;
use crate::routes::ApiError;
use crate::state::AppState;

/// The most cards a pack holds (the pack opener's limit).
pub const MAX_CARDS: usize = 14;
/// How far back the grant jobs look: events that started, and seasons that ended, this long ago
/// at most (so a server that gains packs does not grant a pack for every old event).
pub const LOOKBACK_SECS: i64 = 14 * 86_400;
const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Event,
    Season,
    Collection,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Event => "event",
            Kind::Season => "season",
            Kind::Collection => "collection",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "event" => Some(Kind::Event),
            "season" => Some(Kind::Season),
            "collection" => Some(Kind::Collection),
            _ => None,
        }
    }
}

/// What a card is: a player's card of a season, one of their move cards (the hit card), whiff
/// cards, or a moment (1 of 1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardKind {
    #[default]
    Player,
    Move,
    Whiff,
    Moment,
}

impl CardKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CardKind::Player => "player",
            CardKind::Move => "move",
            CardKind::Whiff => "whiff",
            CardKind::Moment => "moment",
        }
    }

    pub fn parse(s: &str) -> Option<CardKind> {
        [CardKind::Player, CardKind::Move, CardKind::Whiff, CardKind::Moment].into_iter().find(|k| k.as_str() == s)
    }
}

/// One card in a pack's snapshot. `account` and `season` are the card's player and season (a
/// move card's too); `card_ref` names a move or whiff card (`<character>/<move>`, or
/// `<character>/<move>/<variant>` for the `bare` or `fx` silhouette) or a moment (its id).
/// Snapshots stored before move cards read as player cards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub account: i64,
    pub season: i64,
    pub rarity: Rarity,
    pub foil: bool,
    #[serde(default)]
    pub kind: CardKind,
    #[serde(default)]
    pub card_ref: String,
}

impl Slot {
    /// A player card.
    pub fn player(account: i64, season: i64, rarity: Rarity, foil: bool) -> Slot {
        Slot { account, season, rarity, foil, kind: CardKind::Player, card_ref: String::new() }
    }
}

/// A move or whiff card's reference split: `(character, move, variant)`; `variant` is `full`,
/// `bare` or `fx`.
pub fn split_ref(card_ref: &str) -> Option<(&str, &str, &str)> {
    let mut it = card_ref.split('/');
    let (c, m) = (it.next()?, it.next()?);
    let v = it.next().unwrap_or("full");
    (it.next().is_none() && !c.is_empty() && !m.is_empty() && matches!(v, "full" | "bare" | "fx")).then_some((c, m, v))
}

/// The Monday 00:00 UTC that starts the ISO week holding `t`.
pub fn week_start(t: i64) -> i64 {
    let day = t.div_euclid(DAY);
    // 1970-01-01 was a Thursday: day 0 is 3 days after a Monday.
    (day - (day + 3).rem_euclid(7)) * DAY
}

/// The season `t` falls in: the latest that started at or before it.
async fn season_at(conn: &mut SqliteConnection, t: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM ladder_seasons WHERE started_at <= ? ORDER BY started_at DESC, id DESC LIMIT 1")
        .bind(t)
        .fetch_optional(&mut *conn)
        .await
}

/// The snapshot of `accounts`' cards in `deck`, in order, at most [`MAX_CARDS`]; accounts with
/// no card that season are left out.
pub async fn snapshot(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    deck: &Deck,
    accounts: &[i64],
) -> Result<Vec<Slot>, ApiError> {
    let mut out = Vec::new();
    for &a in accounts {
        if out.len() >= MAX_CARDS {
            break;
        }
        if let Some(c) = deck.card(conn, cfg, a).await? {
            out.push(Slot::player(a, deck.season, c.rarity(), c.foil));
        }
    }
    Ok(out)
}

// ---- move cards ------------------------------------------------------------------------------

/// The odds of each added slot's rarity, in parts per thousand: common 70 %, rare 22 %, ultra
/// 6.5 %, secret 1.5 %.
pub const ODDS: [(Rarity, u32); 4] =
    [(Rarity::Common, 700), (Rarity::Rare, 220), (Rarity::Ultra, 65), (Rarity::Secret, 15)];
/// After this many packs in a row without an ultra-or-better card, the next one has one (if its
/// pool does).
pub const PITY_AT: i64 = 10;
/// The longest run of whiffs that earns a whiff card.
pub const WHIFF_STREAK: u32 = 3;

/// The move slots a pack of `kind` adds after its player cards.
pub fn added_slots(kind: Kind) -> usize {
    match kind {
        Kind::Event => 2,
        Kind::Collection => 3,
        Kind::Season => 5,
    }
}

/// A grant's random numbers: SplitMix64 seeded with `sha256(account, kind, source)`, so the same
/// grant always rolls the same cards.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn seeded(account: i64, kind: Kind, source: i64) -> Rng {
        let h = Sha256::digest(format!("{account}|{}|{source}", kind.as_str()).as_bytes());
        Rng(u64::from_le_bytes(h[..8].try_into().unwrap_or_default()))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n` (`n` > 0).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// A rarity by [`ODDS`].
    pub fn rarity(&mut self) -> Rarity {
        let mut r = (self.next_u64() % 1000) as u32;
        for (rarity, p) in ODDS {
            if r < p {
                return rarity;
            }
            r -= p;
        }
        Rarity::Secret
    }
}

const RARITIES: [Rarity; 4] = [Rarity::Common, Rarity::Rare, Rarity::Ultra, Rarity::Secret];

fn step(r: Rarity, by: i32) -> Rarity {
    RARITIES[(r as i32 + by).clamp(0, 3) as usize]
}

/// A move card's rarity from its badge's tier: I–II common, III rare, IV ultra, V secret; the
/// season's #1 holder's (`shine`) at least ultra.
pub fn move_rarity(tier: u8, shine: bool) -> Rarity {
    let r = match tier {
        0..=2 => Rarity::Common,
        3 => Rarity::Rare,
        4 => Rarity::Ultra,
        _ => Rarity::Secret,
    };
    if shine {
        r.max(Rarity::Ultra)
    } else {
        r
    }
}

/// One card a pack may draw.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PoolCard {
    pub account: i64,
    pub season: i64,
    pub kind: CardKind,
    pub card_ref: String,
    pub rarity: Rarity,
}

impl PoolCard {
    fn slot(&self) -> Slot {
        Slot {
            account: self.account,
            season: self.season,
            rarity: self.rarity,
            foil: false,
            kind: self.kind,
            card_ref: self.card_ref.clone(),
        }
    }
}

/// The move and whiff cards of `moves` (one player's season, or several): for each badge held
/// (`holds`) its move card at [`move_rarity`], the same for each projectile or tether card of
/// that move (`laser`, `hookshot`), the bare silhouette at the same rarity and the effect-only
/// one (`fx`) a step higher when the art pack has them (`has_art(path)`); for a longest whiff
/// run of [`WHIFF_STREAK`] or more, its whiff card a step lower than the move card. Sorted.
pub fn pool(moves: &[crate::moves::PlayerMove], has_art: &dyn Fn(&str) -> bool) -> Vec<PoolCard> {
    let mut out = Vec::new();
    for m in moves {
        let (ch, rarity) = (m.character.as_str(), move_rarity(m.tier, m.shine));
        let card =
            |kind, card_ref: String, rarity| PoolCard { account: m.account, season: m.season, kind, card_ref, rarity };
        if m.holds {
            let mut names = vec![m.mv.as_str()];
            names.extend(crate::movecards::projectiles_of(ch, &m.mv));
            names.dedup();
            for name in names.into_iter().filter(|n| crate::movecards::can_earn(ch, n)) {
                out.push(card(CardKind::Move, format!("{ch}/{name}"), rarity));
                let art = |v: &str| {
                    has_art(&format!("badges/{ch}/{name}-{v}.svg")) || has_art(&format!("badges/any/{name}-{v}.svg"))
                };
                if art("bare") {
                    out.push(card(CardKind::Move, format!("{ch}/{name}/bare"), rarity));
                }
                if art("fx") {
                    out.push(card(CardKind::Move, format!("{ch}/{name}/fx"), step(rarity, 1)));
                }
            }
        }
        if m.whiff_streak >= WHIFF_STREAK && m.whiffs > 0 && crate::movecards::can_earn(ch, &m.mv) {
            out.push(card(CardKind::Whiff, format!("{ch}/{}", m.mv), step(rarity, -1)));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The `n` added slots of a pack whose player cards are `players`, drawn from `pool`: each a
/// rarity by [`ODDS`] and an unused card of it (none: the nearest lower rarity, then higher).
/// Pity (`pity`): when the pack has no ultra-or-better card the last slot takes one from the pool,
/// if it has any. The floor: when the pack has no rare-or-better card the last slot takes the
/// pool's best. Fewer than `n` when the pool runs out.
pub fn roll(rng: &mut Rng, pool: &[PoolCard], players: &[Slot], n: usize, pity: bool) -> Vec<Slot> {
    let mut used = vec![false; pool.len()];
    let mut picked: Vec<usize> = Vec::new();
    let pick_of = |rng: &mut Rng, used: &[bool], f: &dyn Fn(Rarity) -> bool| {
        let free: Vec<usize> = (0..pool.len()).filter(|&i| !used[i] && f(pool[i].rarity)).collect();
        (!free.is_empty()).then(|| free[rng.below(free.len())])
    };
    for _ in 0..n {
        let want = rng.rarity();
        let mut order: Vec<Rarity> = RARITIES.iter().copied().filter(|r| *r <= want).rev().collect();
        order.extend(RARITIES.iter().copied().filter(|r| *r > want));
        let Some(i) = order.into_iter().find_map(|r| pick_of(rng, &used, &|x| x == r)) else { break };
        used[i] = true;
        picked.push(i);
    }
    let best = |picked: &[usize]| {
        players.iter().map(|s| s.rarity).chain(picked.iter().map(|&i| pool[i].rarity)).max().unwrap_or(Rarity::Common)
    };
    if let Some(&last) = picked.last() {
        // The last slot is put back while it is chosen again.
        let others = &picked[..picked.len() - 1];
        used[last] = false;
        let mut take = last;
        if pity && best(&picked) < Rarity::Ultra {
            take = pick_of(rng, &used, &|r| r >= Rarity::Ultra).unwrap_or(last);
        }
        let with = |t: usize| others.iter().copied().chain([t]).collect::<Vec<_>>();
        if best(&with(take)) < Rarity::Rare {
            let top = (0..pool.len()).filter(|&i| !used[i]).map(|i| pool[i].rarity).max();
            if let Some(top) = top.filter(|r| *r >= Rarity::Rare) {
                take = pick_of(rng, &used, &|r| r == top).unwrap_or(take);
            }
        }
        let n = picked.len();
        picked[n - 1] = take;
    }
    picked.into_iter().map(|i| pool[i].slot()).collect()
}

/// Whether the art pack has `path` (`badges/fox/shine-fx.svg`).
fn art_has(state: &AppState) -> impl Fn(&str) -> bool {
    let root = state.cfg.art.as_ref().map(crate::art::ArtConfig::root);
    move |path: &str| root.as_ref().is_some_and(|r| r.join(path).is_file())
}

/// Whether `who` lets their cards go into other accounts' packs (`card_in_packs`, on by default;
/// one setting for this use alone, apart from `recaps_public`). An unknown account: yes.
pub async fn in_others_packs(conn: &mut SqliteConnection, who: i64) -> Result<bool, sqlx::Error> {
    let on: Option<i64> = sqlx::query_scalar("SELECT card_in_packs FROM accounts WHERE id = ?")
        .bind(who)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(on != Some(0))
}

/// The accounts `slot` shows: its owner, and for a moment the opponent it was landed on too.
pub async fn shown(conn: &mut SqliteConnection, slot: &Slot) -> Result<Vec<i64>, sqlx::Error> {
    let mut out = vec![slot.account];
    if slot.kind == CardKind::Moment {
        if let Ok(id) = slot.card_ref.parse::<i64>() {
            let other: Option<i64> = sqlx::query_scalar(
                "SELECT CASE m.side WHEN 0 THEN s.b ELSE s.a END
                 FROM card_moments m JOIN ladder_games g ON g.id = m.game_id JOIN ladder_sets s ON s.id = g.set_id
                 WHERE m.id = ?",
            )
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
            out.extend(other.filter(|o| !out.contains(o)));
        }
    }
    Ok(out)
}

/// Whether `slot` may go into `account`'s pack: every player it shows, other than `account`,
/// allows their cards in others' packs ([`in_others_packs`]); a card of two players needs both.
pub async fn may_pack(conn: &mut SqliteConnection, account: i64, slot: &Slot) -> Result<bool, sqlx::Error> {
    for who in shown(conn, slot).await? {
        if who != account && !in_others_packs(conn, who).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The pool of a pack for `account` holding `players`: the move and whiff cards of the players
/// whose cards are in it and of `account` themself, of those cards' seasons. Anonymised accounts,
/// and other accounts that keep their cards out of others' packs, add none.
async fn pack_pool(
    conn: &mut SqliteConnection,
    state: &AppState,
    account: i64,
    players: &[Slot],
) -> Result<Vec<PoolCard>, ApiError> {
    let mut subjects: Vec<(i64, i64)> = Vec::new();
    for s in players {
        for who in [s.account, account] {
            if !subjects.contains(&(who, s.season)) {
                subjects.push((who, s.season));
            }
        }
    }
    let has_art = art_has(state);
    let mut out = Vec::new();
    for (who, season) in subjects {
        if crate::anonymise::is_anonymised(conn, who).await? {
            continue;
        }
        if who != account && !in_others_packs(conn, who).await? {
            continue;
        }
        let all = crate::moves::season(conn, season).await?;
        let mine: Vec<_> = all.iter().filter(|m| m.account == who).cloned().collect();
        out.extend(pool(&mine, &has_art));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// `account`'s own oldest moment whose figure is in (`svg_ready`) and that no pack has taken yet,
/// as its pack slot (secret, never foil). At most one goes into a pack. A moment shows its
/// opponent too: one whose opponent keeps their cards out of others' packs is passed over (and
/// waits, ungranted, should they allow it later).
pub async fn moment_slot(conn: &mut SqliteConnection, account: i64) -> Result<Option<(i64, Slot)>, sqlx::Error> {
    let row: Option<(i64, i64, i64)> = sqlx::query_as(
        "SELECT m.id, m.account_id, m.season_id FROM card_moments m
         JOIN ladder_games g ON g.id = m.game_id JOIN ladder_sets s ON s.id = g.set_id
         LEFT JOIN accounts o ON o.id = CASE m.side WHEN 0 THEN s.b ELSE s.a END
         WHERE m.account_id = ? AND m.svg_ready = 1 AND m.granted = 0
           AND (o.id IS NULL OR o.id = m.account_id OR o.card_in_packs = 1)
         ORDER BY m.id LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|(id, a, season)| {
        let slot =
            Slot { account: a, season, rarity: Rarity::Secret, foil: false, kind: CardKind::Moment, card_ref: id.to_string() };
        (id, slot)
    }))
}

/// Stores one grant unless the account already has that pack. Returns whether it was new. A
/// pack with no cards is not stored. After `cards` (the player cards) comes the account's next
/// ready moment ([`moment_slot`]), if the pack has room, then the move slots, rolled here
/// ([`roll`]) with the moment among the pack's other cards and never past [`MAX_CARDS`]; the
/// account's pity is counted.
pub async fn grant(
    state: &AppState,
    account: i64,
    kind: Kind,
    source: i64,
    cards: &[Slot],
    now: i64,
) -> Result<bool, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    // Other players' cards only with their leave ([`may_pack`]).
    let mut kept = Vec::with_capacity(cards.len());
    for c in cards {
        if may_pack(&mut tx, account, c).await? {
            kept.push(c.clone());
        }
    }
    let cards = kept.as_slice();
    if cards.is_empty() {
        return Ok(false);
    }
    let have: Option<i64> =
        sqlx::query_scalar("SELECT id FROM pack_grants WHERE account_id = ? AND kind = ? AND source_id = ?")
            .bind(account)
            .bind(kind.as_str())
            .bind(source)
            .fetch_optional(&mut *tx)
            .await?;
    if have.is_some() {
        return Ok(false);
    }
    let since: i64 = sqlx::query_scalar("SELECT since_ultra FROM pack_pity WHERE account_id = ?")
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or(0);
    let mut all = cards.to_vec();
    if all.len() < MAX_CARDS {
        if let Some((id, slot)) = moment_slot(&mut tx, account).await? {
            // A concurrent grant that took it first wins: the slot is dropped.
            let took = sqlx::query("UPDATE card_moments SET granted = 1 WHERE id = ? AND granted = 0")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            if took.rows_affected() == 1 {
                all.push(slot);
            }
        }
    }
    let n = added_slots(kind).min(MAX_CARDS.saturating_sub(all.len()));
    if n > 0 {
        let pool = pack_pool(&mut tx, state, account, cards).await?;
        let rolled = roll(&mut Rng::seeded(account, kind, source), &pool, &all, n, since >= PITY_AT);
        all.extend(rolled);
    }
    let json = serde_json::to_string(&all).map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO pack_grants (account_id, kind, source_id, granted_at, contents_json) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(account)
    .bind(kind.as_str())
    .bind(source)
    .bind(now)
    .bind(json)
    .execute(&mut *tx)
    .await?;
    // A moment card's clip is rendered once it is given out (`crate::clips`).
    for slot in all.iter().filter(|s| s.kind == CardKind::Moment) {
        if let Ok(moment) = slot.card_ref.parse::<i64>() {
            crate::clips::queue(&mut tx, moment, now).await?;
        }
    }
    let since = if all.iter().any(|c| c.rarity >= Rarity::Ultra) { 0 } else { since + 1 };
    sqlx::query(
        "INSERT INTO pack_pity (account_id, since_ultra) VALUES (?1, ?2)
         ON CONFLICT (account_id) DO UPDATE SET since_ultra = ?2",
    )
    .bind(account)
    .bind(since)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Accounts that already hold a `kind` pack from `source`.
async fn granted(conn: &mut SqliteConnection, kind: Kind, source: i64) -> Result<HashSet<i64>, sqlx::Error> {
    Ok(sqlx::query_scalar("SELECT account_id FROM pack_grants WHERE kind = ? AND source_id = ?")
        .bind(kind.as_str())
        .bind(source)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect())
}

/// Event packs for complete event `event`: one per entrant owned by an account. Returns how many
/// were new.
pub async fn grant_event(state: &AppState, event: i64, now: i64) -> Result<usize, ApiError> {
    let Some(cfg) = state.cfg.ladder.as_ref() else { return Ok(0) };
    let ev = crate::results::load_events(&state.db).await?.into_iter().find(|e| e.summary.id == event);
    let Some(ev) = ev.filter(|e| e.summary.state == "complete") else { return Ok(0) };
    let mut conn = state.db.acquire().await?;
    let have = granted(&mut conn, Kind::Event, event).await?;
    let entrants: Vec<i64> = ev.accounts.iter().flatten().copied().filter(|a| !have.contains(a)).collect();
    if entrants.is_empty() {
        return Ok(0);
    }
    let start = ev.summary.starts_at.unwrap_or(ev.summary.created_at);
    let Some(season) = season_at(&mut conn, start).await? else { return Ok(0) };
    let Some(deck) = Deck::open(&state.db, &mut conn, cfg, season).await? else { return Ok(0) };
    let mut podium: Vec<(u32, i64)> = crate::results::placings(&ev)
        .into_iter()
        .filter(|p| p.place <= crate::ladder::finish::MEDAL_PLACES)
        .filter_map(|p| p.account_id.map(|a| (p.place, a)))
        .collect();
    podium.sort();
    let podium: Vec<i64> = podium.into_iter().map(|p| p.1).take(3).collect();
    let top = snapshot(&mut conn, cfg, &deck, &podium).await?;
    let mut n = 0;
    for a in entrants {
        let mut cards = top.clone();
        cards.extend(snapshot(&mut conn, cfg, &deck, &[a]).await?);
        if grant(state, a, Kind::Event, event, &cards, now).await? {
            n += 1;
        }
    }
    Ok(n)
}

/// Season packs for ended season `season`: one per account rated that season. Returns how many
/// were new; none while the season is open.
pub async fn grant_season(state: &AppState, season: i64, now: i64) -> Result<usize, ApiError> {
    let Some(cfg) = state.cfg.ladder.as_ref() else { return Ok(0) };
    let mut conn = state.db.acquire().await?;
    let ended: Option<Option<i64>> = sqlx::query_scalar("SELECT ended_at FROM ladder_seasons WHERE id = ?")
        .bind(season)
        .fetch_optional(&mut *conn)
        .await?;
    if !matches!(ended, Some(Some(_))) {
        return Ok(0);
    }
    let have = granted(&mut conn, Kind::Season, season).await?;
    let rated: Vec<i64> = sqlx::query_scalar("SELECT account_id FROM ladder_ratings WHERE season_id = ? ORDER BY account_id")
        .bind(season)
        .fetch_all(&mut *conn)
        .await?;
    let Some(deck) = Deck::open(&state.db, &mut conn, cfg, season).await? else { return Ok(0) };
    let mut n = 0;
    for a in rated.into_iter().filter(|a| !have.contains(a)) {
        // The players beaten, the most-beaten first.
        let beaten: Vec<i64> = sqlx::query_scalar(
            "SELECT CASE WHEN a = ?1 THEN b ELSE a END AS opp FROM ladder_sets
             WHERE season_id = ?2 AND state = 'done' AND winner = ?1 AND (a = ?1 OR b = ?1)
             GROUP BY opp ORDER BY COUNT(*) DESC, opp",
        )
        .bind(a)
        .bind(season)
        .fetch_all(&mut *conn)
        .await?;
        let mut accounts = vec![a];
        accounts.extend(beaten);
        let cards = snapshot(&mut conn, cfg, &deck, &accounts).await?;
        // No card of their own (anonymised): no pack.
        if cards.first().is_some_and(|c| c.account == a) && grant(state, a, Kind::Season, season, &cards, now).await? {
            n += 1;
        }
    }
    Ok(n)
}

/// Collection packs for the ISO week starting `week` (a Monday 00:00 UTC, [`week_start`]): one
/// per account that finished a set that week, with the cards of the players they played (the
/// most-played first). Returns how many were new.
pub async fn grant_week(state: &AppState, week: i64, now: i64) -> Result<usize, ApiError> {
    let Some(cfg) = state.cfg.ladder.as_ref() else { return Ok(0) };
    let week = week_start(week);
    let mut conn = state.db.acquire().await?;
    let have = granted(&mut conn, Kind::Collection, week).await?;
    // (player, opponent, season, sets) for every finished set of the week.
    let rows: Vec<(i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT p, o, season_id, COUNT(*) FROM (
             SELECT a AS p, b AS o, season_id FROM ladder_sets WHERE state = 'done' AND ended_at >= ?1 AND ended_at < ?2
             UNION ALL
             SELECT b AS p, a AS o, season_id FROM ladder_sets WHERE state = 'done' AND ended_at >= ?1 AND ended_at < ?2)
         GROUP BY p, o, season_id ORDER BY p, COUNT(*) DESC, o",
    )
    .bind(week)
    .bind(week + WEEK)
    .fetch_all(&mut *conn)
    .await?;
    let mut decks: Vec<Deck> = Vec::new();
    let mut by_player: Vec<(i64, Vec<(i64, i64)>)> = Vec::new();
    for (p, o, season, _) in rows {
        match by_player.last_mut() {
            Some((q, v)) if *q == p => v.push((o, season)),
            _ => by_player.push((p, vec![(o, season)])),
        }
    }
    let mut n = 0;
    for (p, opps) in by_player.into_iter().filter(|(p, _)| !have.contains(p)) {
        let mut cards = Vec::new();
        let mut seen = HashSet::new();
        for (o, season) in opps {
            if cards.len() >= MAX_CARDS || !seen.insert(o) {
                continue;
            }
            if !decks.iter().any(|d| d.season == season) {
                if let Some(d) = Deck::open(&state.db, &mut conn, cfg, season).await? {
                    decks.push(d);
                }
            }
            let Some(deck) = decks.iter().find(|d| d.season == season) else { continue };
            cards.extend(snapshot(&mut conn, cfg, deck, &[o]).await?);
        }
        if grant(state, p, Kind::Collection, week, &cards, now).await? {
            n += 1;
        }
    }
    Ok(n)
}

/// The grant jobs, run once a minute: event packs for events that finished in the last
/// [`LOOKBACK_SECS`], season packs for seasons that ended in it, and collection packs for the
/// last whole ISO week. Idempotent.
pub async fn tick(state: &AppState, now: i64) -> Result<usize, ApiError> {
    if state.cfg.ladder.is_none() {
        return Ok(0);
    }
    let since = now - LOOKBACK_SECS;
    let events: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM events WHERE state = 'complete' AND COALESCE(starts_at, created_at) >= ? ORDER BY id",
    )
    .bind(since)
    .fetch_all(&state.db)
    .await?;
    let mut n = 0;
    for e in events {
        n += grant_event(state, e, now).await?;
    }
    let seasons: Vec<i64> = sqlx::query_scalar("SELECT id FROM ladder_seasons WHERE ended_at >= ? ORDER BY id")
        .bind(since)
        .fetch_all(&state.db)
        .await?;
    for s in seasons {
        n += grant_season(state, s, now).await?;
    }
    n += grant_week(state, week_start(now) - WEEK, now).await?;
    Ok(n)
}

/// Spawns the once-a-minute grant job when `[ladder]` is configured.
pub fn start(state: &AppState) {
    if state.cfg.ladder.is_none() {
        return;
    }
    let st = state.clone();
    let job = tokio::spawn(async move {
        // The first run a minute after the start, then once a minute.
        let minute = std::time::Duration::from_secs(60);
        let mut every = tokio::time::interval_at(tokio::time::Instant::now() + minute, minute);
        loop {
            every.tick().await;
            match tick(&st, now_unix()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(packs = n, "card packs granted"),
                Err(e) => tracing::warn!(error = ?e, "card pack grants failed"),
            }
        }
    });
    state.tasks.add(job.abort_handle());
}

// ---- reading and opening ---------------------------------------------------------------------

/// One pack as its owner sees it.
#[derive(Clone, Debug, Serialize)]
pub struct Pack {
    pub id: i64,
    pub kind: Kind,
    pub source_id: i64,
    pub granted_at: i64,
    pub opened_at: Option<i64>,
    pub cards: Vec<Slot>,
}

type PackRow = (i64, String, i64, i64, Option<i64>, String);

fn pack_of(r: PackRow) -> Result<Pack, ApiError> {
    Ok(Pack {
        id: r.0,
        kind: Kind::parse(&r.1).ok_or_else(|| ApiError::internal(format_args!("pack {} kind {}", r.0, r.1)))?,
        source_id: r.2,
        granted_at: r.3,
        opened_at: r.4,
        cards: serde_json::from_str(&r.5).map_err(ApiError::internal)?,
    })
}

/// `account`'s unopened packs, oldest first.
pub async fn unopened(conn: &mut SqliteConnection, account: i64) -> Result<Vec<Pack>, ApiError> {
    let rows: Vec<PackRow> = sqlx::query_as(
        "SELECT id, kind, source_id, granted_at, opened_at, contents_json FROM pack_grants
         WHERE account_id = ? AND opened_at IS NULL ORDER BY granted_at, id",
    )
    .bind(account)
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter().map(pack_of).collect()
}

/// Pack `id` of `account` (another account's pack is not found).
pub async fn get(conn: &mut SqliteConnection, account: i64, id: i64) -> Result<Option<Pack>, ApiError> {
    let row: Option<PackRow> = sqlx::query_as(
        "SELECT id, kind, source_id, granted_at, opened_at, contents_json FROM pack_grants
         WHERE id = ? AND account_id = ?",
    )
    .bind(id)
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    row.map(pack_of).transpose()
}

/// Opens `account`'s pack `id`: marks it opened and adds its cards to the collection, the first
/// time only. Returns the pack (`None`: no such pack of theirs). A card whose player has since
/// kept their cards out of others' packs ([`may_pack`]) is taken out of the pack as it opens (an
/// own moment so taken waits, ungranted, as in [`moment_slot`]).
pub async fn open(state: &AppState, account: i64, id: i64, now: i64) -> Result<Option<Pack>, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let done = sqlx::query("UPDATE pack_grants SET opened_at = ? WHERE id = ? AND account_id = ? AND opened_at IS NULL")
        .bind(now)
        .bind(id)
        .bind(account)
        .execute(&mut *tx)
        .await?;
    let Some(mut pack) = get(&mut tx, account, id).await? else { return Ok(None) };
    if done.rows_affected() == 1 {
        let mut kept = Vec::with_capacity(pack.cards.len());
        for c in std::mem::take(&mut pack.cards) {
            if may_pack(&mut tx, account, &c).await? {
                kept.push(c);
            } else if c.kind == CardKind::Moment && c.account == account {
                if let Ok(moment) = c.card_ref.parse::<i64>() {
                    sqlx::query("UPDATE card_moments SET granted = 0 WHERE id = ?").bind(moment).execute(&mut *tx).await?;
                }
            }
        }
        pack.cards = kept;
        let json = serde_json::to_string(&pack.cards).map_err(ApiError::internal)?;
        sqlx::query("UPDATE pack_grants SET contents_json = ? WHERE id = ?").bind(json).bind(id).execute(&mut *tx).await?;
        for c in &pack.cards {
            let rarity = serde_json::to_value(c.rarity).map_err(ApiError::internal)?;
            sqlx::query(
                "INSERT INTO card_collection (account_id, card_kind, card_account, season_id, card_ref, count, rarity,
                     foil, first_at, last_at)
                 VALUES (?1, ?7, ?2, ?3, ?8, 1, ?4, ?5, ?6, ?6)
                 ON CONFLICT (account_id, card_kind, card_account, season_id, card_ref) DO UPDATE SET
                     count = count + 1, last_at = ?6,
                     rarity = CASE WHEN instr('commonrareultrasecret', excluded.rarity) > instr('commonrareultrasecret', rarity)
                         THEN excluded.rarity ELSE rarity END,
                     foil = MAX(foil, excluded.foil)",
            )
            .bind(account)
            .bind(c.account)
            .bind(c.season)
            .bind(rarity.as_str().unwrap_or("common"))
            .bind(c.foil)
            .bind(now)
            .bind(c.kind.as_str())
            .bind(&c.card_ref)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(Some(pack))
}

/// One card an account owns.
#[derive(Clone, Debug, Serialize)]
pub struct Owned {
    pub kind: CardKind,
    pub card_ref: String,
    pub account: i64,
    pub season: i64,
    pub count: i64,
    pub rarity: String,
    pub foil: bool,
    pub first_at: i64,
}

/// `account`'s collection, newest first.
pub async fn collection(conn: &mut SqliteConnection, account: i64) -> Result<Vec<Owned>, ApiError> {
    type Row = (String, String, i64, i64, i64, String, bool, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT card_kind, card_ref, card_account, season_id, count, rarity, foil, first_at FROM card_collection
         WHERE account_id = ? ORDER BY last_at DESC, season_id DESC, card_account, card_kind, card_ref",
    )
    .bind(account)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(kind, card_ref, a, s, count, rarity, foil, first_at)| Owned {
            kind: CardKind::parse(&kind).unwrap_or_default(),
            card_ref,
            account: a,
            season: s,
            count,
            rarity,
            foil,
            first_at,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks_start_on_monday_utc() {
        // 2026-12-07 00:00 UTC is a Monday.
        let monday = 1_796_601_600;
        assert_eq!(week_start(monday), monday);
        assert_eq!(week_start(monday + 6 * DAY + 86_399), monday);
        assert_eq!(week_start(monday - 1), monday - WEEK);
    }

    fn pm(character: &str, mv: &str, tier: u8, holds: bool, whiff_streak: u32) -> crate::moves::PlayerMove {
        crate::moves::PlayerMove {
            account: 7,
            season: 1,
            character: character.into(),
            mv: mv.into(),
            hits: if holds { 12 } else { 2 },
            whiffs: whiff_streak,
            kills: 0,
            vals: Vec::new(),
            kill_idx: Vec::new(),
            whiff_vals: Vec::new(),
            whiff_streak,
            angle: 0.0,
            best: 0.0,
            holds,
            share: 0.0,
            tier,
            shine: false,
        }
    }

    fn card(i: usize, rarity: Rarity) -> PoolCard {
        PoolCard { account: 1, season: 1, kind: CardKind::Move, card_ref: format!("fox/m{i}"), rarity }
    }

    /// Many cards of every rarity: the odds are never bent by the pool running out.
    fn wide_pool() -> Vec<PoolCard> {
        (0..400).map(|i| card(i, RARITIES[i % 4])).collect()
    }

    #[test]
    fn rarities_follow_tiers_shine_and_whiffs() {
        assert_eq!(
            [1, 2, 3, 4, 5].map(|t| move_rarity(t, false)),
            [Rarity::Common, Rarity::Common, Rarity::Rare, Rarity::Ultra, Rarity::Secret]
        );
        assert_eq!(move_rarity(1, true), Rarity::Ultra);
        assert_eq!(move_rarity(5, true), Rarity::Secret);
        let no_art = |_: &str| false;
        let p = pool(
            &[pm("fox", "shine", 3, true, 4), pm("fox", "neutral_b", 4, true, 0), pm("falcon", "knee", 1, false, 5)],
            &no_art,
        );
        let got: Vec<(CardKind, &str, Rarity)> = p.iter().map(|c| (c.kind, c.card_ref.as_str(), c.rarity)).collect();
        assert_eq!(
            got,
            [
                (CardKind::Move, "fox/laser", Rarity::Ultra),
                (CardKind::Move, "fox/neutral_b", Rarity::Ultra),
                (CardKind::Move, "fox/shine", Rarity::Rare),
                (CardKind::Whiff, "falcon/knee", Rarity::Common),
                (CardKind::Whiff, "fox/shine", Rarity::Common),
            ],
            "the knee is not held: only its whiff card; the laser comes with neutral_b"
        );
        assert!(pool(&[pm("fox", "shine", 3, false, 2)], &no_art).is_empty(), "a run of 2 whiffs earns nothing");
        // Variants: only with their silhouette in the art pack; fx a step rarer.
        let art = |p: &str| p == "badges/fox/shine-fx.svg" || p == "badges/any/shine-bare.svg";
        let p = pool(&[pm("fox", "shine", 3, true, 0)], &art);
        let got: Vec<(&str, Rarity)> = p.iter().map(|c| (c.card_ref.as_str(), c.rarity)).collect();
        assert_eq!(
            got,
            [("fox/shine", Rarity::Rare), ("fox/shine/bare", Rarity::Rare), ("fox/shine/fx", Rarity::Ultra)]
        );
        assert_eq!(split_ref("fox/shine/fx"), Some(("fox", "shine", "fx")));
        assert_eq!(split_ref("fox/shine"), Some(("fox", "shine", "full")));
        assert_eq!(split_ref("fox"), None);
        assert_eq!(split_ref("fox/shine/x"), None);
    }

    #[test]
    fn slots_stored_before_kinds_read_as_player_cards() {
        let s: Vec<Slot> = serde_json::from_str(r#"[{"account":3,"season":1,"rarity":"rare","foil":false}]"#).unwrap();
        assert_eq!(s, [Slot::player(3, 1, Rarity::Rare, false)]);
    }

    /// Over many grants the rolled rarities match the odds (a rare player card in each pack, so
    /// the floor never steps in, and no pity).
    #[test]
    fn the_odds_hold_over_many_seeds() {
        let pool = wide_pool();
        let players = [Slot::player(1, 1, Rarity::Rare, false)];
        let mut n = [0_u32; 4];
        let packs = 20_000;
        for source in 0..packs {
            for s in roll(&mut Rng::seeded(1, Kind::Collection, source), &pool, &players, 3, false) {
                n[s.rarity as usize] += 1;
            }
        }
        let total = f64::from(n.iter().sum::<u32>());
        assert_eq!(total, 3.0 * packs as f64);
        for (i, (_, p)) in ODDS.iter().enumerate() {
            let want = f64::from(*p) / 1000.0;
            let got = f64::from(n[i]) / total;
            // 60,000 draws: 4 standard deviations is under 0.8 points for the commons.
            let sd = (want * (1.0 - want) / total).sqrt();
            assert!((got - want).abs() < 4.0 * sd, "{i}: {got} vs {want}");
        }
    }

    #[test]
    fn a_grant_rolls_the_same_cards_every_time() {
        let pool = wide_pool();
        let a = roll(&mut Rng::seeded(4, Kind::Season, 2), &pool, &[], 5, false);
        assert_eq!(a, roll(&mut Rng::seeded(4, Kind::Season, 2), &pool, &[], 5, false));
        assert_ne!(a, roll(&mut Rng::seeded(4, Kind::Season, 3), &pool, &[], 5, false));
        assert_ne!(a, roll(&mut Rng::seeded(4, Kind::Event, 2), &pool, &[], 5, false));
        let refs: HashSet<_> = a.iter().map(|s| s.card_ref.clone()).collect();
        assert_eq!(refs.len(), 5, "no card twice");
    }

    #[test]
    fn the_pool_running_out_takes_the_nearest_rarity() {
        // Only ultras: every slot is one, and a pool of two fills two slots of five.
        let pool = [card(0, Rarity::Ultra), card(1, Rarity::Ultra)];
        let got = roll(&mut Rng::seeded(1, Kind::Season, 1), &pool, &[], 5, false);
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|s| s.rarity == Rarity::Ultra && s.kind == CardKind::Move));
        assert!(roll(&mut Rng::seeded(1, Kind::Season, 1), &[], &[], 5, false).is_empty());
    }

    #[test]
    fn the_floor_gives_every_pack_a_rare_when_the_pool_has_one() {
        // Commons and one rare (and one secret): a pack with only common cards gets the best.
        let mut pool: Vec<PoolCard> = (0..50).map(|i| card(i, Rarity::Common)).collect();
        pool.push(card(50, Rarity::Rare));
        let players = [Slot::player(1, 1, Rarity::Common, false)];
        for source in 0..200 {
            let got = roll(&mut Rng::seeded(1, Kind::Event, source), &pool, &players, 2, false);
            assert!(got.iter().any(|s| s.rarity >= Rarity::Rare), "{source}: {got:?}");
        }
        pool.push(card(51, Rarity::Secret));
        for source in 0..50 {
            let got = roll(&mut Rng::seeded(1, Kind::Event, source), &pool, &players, 2, false);
            assert!(got.iter().any(|s| s.rarity >= Rarity::Rare), "{source}");
            if !got.iter().any(|s| s.rarity == Rarity::Rare) {
                assert_eq!(got[1].rarity, Rarity::Secret, "the floor takes the best one");
            }
        }
        // A rare player card already meets it: the commons stay.
        let rare = [Slot::player(1, 1, Rarity::Rare, false)];
        let commons: Vec<PoolCard> = (0..50).map(|i| card(i, Rarity::Common)).chain([card(50, Rarity::Rare)]).collect();
        let plain = (0..200)
            .filter(|&s| {
                roll(&mut Rng::seeded(1, Kind::Event, s), &commons, &rare, 2, false)
                    .iter()
                    .all(|c| c.rarity == Rarity::Common)
            })
            .count();
        // Both slots common: 0.7² of the packs.
        assert!(plain > 70, "{plain}");
    }

    #[test]
    fn pity_gives_an_ultra_when_due() {
        let mut pool: Vec<PoolCard> =
            (0..50).map(|i| card(i, if i % 2 == 0 { Rarity::Common } else { Rarity::Rare })).collect();
        pool.push(card(50, Rarity::Ultra));
        // A rare player card: the floor stays out of it.
        let players = [Slot::player(1, 1, Rarity::Rare, false)];
        let mut without = 0;
        for source in 0..200 {
            let rolled = roll(&mut Rng::seeded(1, Kind::Collection, source), &pool, &players, 3, false);
            without += usize::from(!rolled.iter().any(|s| s.rarity >= Rarity::Ultra));
            let due = roll(&mut Rng::seeded(1, Kind::Collection, source), &pool, &players, 3, true);
            assert!(due.iter().any(|s| s.rarity >= Rarity::Ultra), "{source}");
        }
        // An ultra or secret roll (8 %) is the only way to the ultra: 0.92³ of the packs miss it.
        assert!(without > 130, "{without}");
        // No ultra in the pool: pity cannot give one.
        let low: Vec<PoolCard> = (0..10).map(|i| card(i, Rarity::Rare)).collect();
        assert!(roll(&mut Rng::seeded(1, Kind::Collection, 1), &low, &players, 3, true)
            .iter()
            .all(|s| s.rarity == Rarity::Rare));
    }

    /// A moment (secret) among the pack's other cards is its ultra-or-better and its rare: pity and
    /// the floor leave the rolled slots alone.
    #[test]
    fn roll_treats_a_moment_as_the_packs_ultra() {
        let moment = Slot {
            account: 1,
            season: 1,
            rarity: Rarity::Secret,
            foil: false,
            kind: CardKind::Moment,
            card_ref: "17".to_owned(),
        };
        let mut pool: Vec<PoolCard> = (0..50).map(|i| card(i, Rarity::Common)).collect();
        pool.push(card(50, Rarity::Ultra));
        // A rare player card meets the floor, so in the comparison only pity can force the ultra.
        let rare = [Slot::player(1, 1, Rarity::Common, false), Slot::player(2, 1, Rarity::Rare, false)];
        let (mut plain, mut unforced) = (0, 0);
        for source in 0..200 {
            let got = roll(&mut Rng::seeded(1, Kind::Collection, source), &pool, &[moment.clone()], 3, true);
            assert_eq!(got.len(), 3);
            assert!(got.iter().all(|s| s.kind == CardKind::Move), "all three from the pool");
            plain += usize::from(got.iter().all(|s| s.rarity == Rarity::Common));
            // Without the moment, pity forces the ultra.
            let due = roll(&mut Rng::seeded(1, Kind::Collection, source), &pool, &rare, 3, true);
            assert!(due.iter().any(|s| s.rarity >= Rarity::Ultra), "{source}");
            // Not the floor: without pity the same pack mostly has no ultra.
            let free = roll(&mut Rng::seeded(1, Kind::Collection, source), &pool, &rare, 3, false);
            unforced += usize::from(free.iter().all(|s| s.rarity < Rarity::Ultra));
        }
        // No forced ultra: most packs stay all common.
        assert!(plain > 100, "{plain}");
        assert!(unforced > 100, "{unforced}");
    }
}
