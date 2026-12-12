//! The one rule for which skin a port shows on a public surface, and where its inputs come from.
//!
//! For a port, in order:
//! 1. the player's own skin, when it is approved, the player's `skin_public` is On, and the port is
//!    verified as theirs (or the game is live: [`for_live`]);
//! 2. else the admin's default for the game's `(character, colour)`, when set and approved. A default
//!    is not the player's data, so it applies when `skin_public` is Off too;
//! 3. else retail.
//!
//! Nothing is cached per game: every surface asks again, so a rejection or a privacy change takes
//! effect everywhere at once.

use sqlx::SqliteConnection;

use super::SkinRow;

/// What a port shows.
#[derive(Clone, Debug)]
pub enum Shown {
    Player(SkinRow),
    Default(SkinRow),
    Retail,
}

impl Shown {
    pub fn skin(&self) -> Option<&SkinRow> {
        match self {
            Shown::Player(s) | Shown::Default(s) => Some(s),
            Shown::Retail => None,
        }
    }

    pub fn why(&self) -> &'static str {
        match self {
            Shown::Player(_) => "player",
            Shown::Default(_) => "default",
            Shown::Retail => "retail",
        }
    }
}

/// The rule, pure. `verified_or_live`: the report is linked to an ingested game for the reporter's
/// own port, or the game is still live (nothing to prove it against yet). A skin counts only when its
/// state is `approved`.
pub fn shown(
    player: Option<&SkinRow>,
    player_public: bool,
    verified_or_live: bool,
    default: Option<&SkinRow>,
) -> Shown {
    if let Some(p) = player {
        if p.approved() && player_public && verified_or_live {
            return Shown::Player(p.clone());
        }
    }
    match default {
        Some(d) if d.approved() => Shown::Default(d.clone()),
        _ => Shown::Retail,
    }
}

/// One port of a game and what it shows. `port` is 1-based.
#[derive(Clone, Debug)]
pub struct PortShown {
    pub port: i64,
    pub character: i64,
    pub colour: i64,
    pub shown: Shown,
}

/// The admin's default skin for `(character, colour)`, whatever its state (the rule checks it).
pub async fn default_for(conn: &mut SqliteConnection, character: i64, colour: i64) -> Result<Option<SkinRow>, sqlx::Error> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM skin_defaults d JOIN skins s ON s.id = d.skin_id WHERE d.character = ? AND d.colour = ?",
        super::cols("s")
    )))
    .bind(character)
    .bind(colour)
    .fetch_optional(&mut *conn)
    .await
}

async fn public_of(conn: &mut SqliteConnection, account: i64) -> Result<bool, sqlx::Error> {
    let on: Option<i64> = sqlx::query_scalar("SELECT skin_public FROM accounts WHERE id = ?")
        .bind(account)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(on.unwrap_or(0) != 0)
}

/// Both ports of ingested game `game_id`: the verified reports only. A skin of another character
/// than the port's is ignored (the engine ignores it too). `Ok(None)`: no such game.
pub async fn for_game_id(conn: &mut SqliteConnection, game_id: i64) -> Result<Option<Vec<PortShown>>, sqlx::Error> {
    type G = (Option<i64>, Option<i64>, i64, i64, Option<i64>, Option<i64>, i64, i64);
    let g: Option<G> = sqlx::query_as(
        "SELECT g.port_a, g.port_b, g.char_a, g.char_b, g.costume_a, g.costume_b, s.a, s.b
         FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id WHERE g.id = ?",
    )
    .bind(game_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((pa, pb, ca, cb, ka, kb, a, b)) = g else { return Ok(None) };
    let mut out = Vec::with_capacity(2);
    for (port, character, colour, acc) in [(pa, ca, ka.unwrap_or(0), a), (pb, cb, kb.unwrap_or(0), b)] {
        let Some(port) = port else { continue };
        let player: Option<SkinRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM skin_reports r JOIN skins s ON s.id = r.skin_id
             WHERE r.game_id = ? AND r.port = ? AND r.verified = 1 AND r.account_id = ?",
            super::cols("s")
        )))
        .bind(game_id)
        .bind(port)
        .bind(acc)
        .fetch_optional(&mut *conn)
        .await?;
        let player = player.filter(|p| p.character == character);
        let public = public_of(conn, acc).await?;
        let default = default_for(conn, character, colour).await?;
        out.push(PortShown { port, character, colour, shown: shown(player.as_ref(), public, true, default.as_ref()) });
    }
    Ok(Some(out))
}

/// The ports of game `game_no` of set `set_id` that have been reported, before the game is ingested:
/// the reports are not verified yet and are used as they are (display only; they are replaced by
/// [`for_game_id`] once the game is stored). A port is listed only when exactly one account reported
/// it: if both players claim it, one of them is wrong and nothing is shown until ingest proves which.
/// A port nobody reported is absent (retail). The port's character and colour are the skin's own.
pub async fn for_live(conn: &mut SqliteConnection, set_id: i64, game_no: i64) -> Result<Vec<PortShown>, sqlx::Error> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT port, account_id FROM skin_reports WHERE set_id = ? AND game_no = ? AND port IN
             (SELECT port FROM skin_reports WHERE set_id = ? AND game_no = ? GROUP BY port HAVING COUNT(*) = 1)
         ORDER BY port",
    )
    .bind(set_id)
    .bind(game_no)
    .bind(set_id)
    .bind(game_no)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for (port, acc) in rows {
        let player: Option<SkinRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM skin_reports r JOIN skins s ON s.id = r.skin_id
             WHERE r.set_id = ? AND r.game_no = ? AND r.port = ? AND r.account_id = ?",
            super::cols("s")
        )))
        .bind(set_id)
        .bind(game_no)
        .bind(port)
        .bind(acc)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(player) = player else { continue };
        let public = public_of(conn, acc).await?;
        let default = default_for(conn, player.character, player.colour).await?;
        let sh = shown(Some(&player), public, true, default.as_ref());
        out.push(PortShown { port, character: player.character, colour: player.colour, shown: sh });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, state: &str) -> SkinRow {
        SkinRow {
            id,
            skin_key: format!("{id:064x}"),
            sha256: format!("{id:064x}"),
            partner_sha256: None,
            partner_file: None,
            nucleus_mod: 1,
            nucleus_file: 1,
            character: 12,
            colour: 0,
            title: "t".into(),
            author: "a".into(),
            page_url: "https://example.org/".into(),
            csp_url: None,
            state: state.into(),
            seed: 0,
            portrait_ready: false,
        }
    }

    fn who(s: &Shown) -> (&'static str, Option<i64>) {
        (s.why(), s.skin().map(|r| r.id))
    }

    #[test]
    fn the_rule_over_every_input() {
        let (ok, pending, rejected) = (row(1, "approved"), row(2, "pending"), row(3, "rejected"));
        let (dflt, dflt_pending) = (row(9, "approved"), row(8, "pending"));
        // The player's approved, public, verified skin wins over the default.
        assert_eq!(who(&shown(Some(&ok), true, true, Some(&dflt))), ("player", Some(1)));
        assert_eq!(who(&shown(Some(&ok), true, true, None)), ("player", Some(1)));
        // Privacy Off: the default applies (it is not the player's data), else retail.
        assert_eq!(who(&shown(Some(&ok), false, true, Some(&dflt))), ("default", Some(9)));
        assert_eq!(who(&shown(Some(&ok), false, true, None)), ("retail", None));
        // Not verified as theirs: the same.
        assert_eq!(who(&shown(Some(&ok), true, false, Some(&dflt))), ("default", Some(9)));
        // Pending and rejected skins never show, nor does a pending default.
        assert_eq!(who(&shown(Some(&pending), true, true, Some(&dflt))), ("default", Some(9)));
        assert_eq!(who(&shown(Some(&rejected), true, true, None)), ("retail", None));
        assert_eq!(who(&shown(Some(&ok), true, true, Some(&dflt_pending))), ("player", Some(1)));
        assert_eq!(who(&shown(None, true, true, Some(&dflt_pending))), ("retail", None));
        // No skin reported.
        assert_eq!(who(&shown(None, true, true, Some(&dflt))), ("default", Some(9)));
        assert_eq!(who(&shown(None, false, false, None)), ("retail", None));
    }
}
