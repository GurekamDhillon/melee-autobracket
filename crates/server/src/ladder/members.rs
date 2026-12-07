//! Members-only: who is in the ladder's Discord server.
//!
//! The account's Discord id comes from Discord sign-in (the identity layer binds it). The
//! member list comes from our bot: every `sync_secs` the server lists the guild's members
//! through Discord's REST API with the bot token (`GET /guilds/{id}/members`, which needs the
//! bot's Server Members privileged intent) and replaces `ladder_members`. Players need no extra
//! OAuth scope: sign-in stays `identify`.

use std::time::Duration;

use serde::Deserialize;
use sqlx::SqliteConnection;

use crate::db::{begin_write, now_unix};
use crate::state::AppState;

#[derive(Deserialize)]
struct Member {
    user: Option<User>,
    #[serde(default)]
    roles: Vec<String>,
}

#[derive(Deserialize)]
struct User {
    id: String,
    #[serde(default)]
    bot: bool,
}

/// Lists the guild's member ids (with `role`, only members holding it), paging 1000 at a time.
pub async fn fetch(
    client: &reqwest::Client,
    api_base: &str,
    guild: &str,
    token: &str,
    role: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut ids = Vec::new();
    let mut after = "0".to_string();
    loop {
        let res = client
            .get(format!("{api_base}/guilds/{guild}/members?limit=1000&after={after}"))
            .header("Authorization", format!("Bot {token}"))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("request failed: {}", e.without_url()))?;
        if !res.status().is_success() {
            return Err(format!("Discord answered {}", res.status()));
        }
        let page: Vec<Member> = res.json().await.map_err(|e| format!("bad member list: {}", e.without_url()))?;
        let n = page.len();
        for m in page {
            let Some(user) = m.user else { continue };
            after = user.id.clone();
            if user.bot || role.is_some_and(|r| !m.roles.iter().any(|x| x == r)) {
                continue;
            }
            ids.push(user.id);
        }
        if n < 1000 {
            return Ok(ids);
        }
    }
}

/// Replaces the member list.
pub async fn replace(state: &AppState, ids: &[String], now: i64) -> Result<(), sqlx::Error> {
    let mut tx = begin_write(&state.db).await?;
    sqlx::query("DELETE FROM ladder_members").execute(&mut *tx).await?;
    for id in ids {
        sqlx::query("INSERT OR IGNORE INTO ladder_members (discord_id, synced_at) VALUES (?, ?)")
            .bind(id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// One sync; errors are logged and leave the old list.
pub async fn sync_once(state: &AppState, client: &reqwest::Client) -> Result<usize, String> {
    let Some(d) = state.cfg.ladder.as_ref().and_then(|l| l.discord.as_ref()) else {
        return Ok(0);
    };
    let token = std::fs::read_to_string(&d.bot_token_file)
        .map_err(|e| format!("reading the bot token file: {e}"))?;
    let ids = fetch(client, &d.api_base, &d.guild_id, token.trim(), d.member_role.as_deref()).await?;
    replace(state, &ids, now_unix()).await.map_err(|e| e.to_string())?;
    Ok(ids.len())
}

pub async fn run(state: AppState) {
    let secs = state
        .cfg
        .ladder
        .as_ref()
        .and_then(|l| l.discord.as_ref())
        .map_or(600, |d| d.sync_secs.max(30));
    let client = reqwest::Client::new();
    let mut every = tokio::time::interval(Duration::from_secs(secs));
    loop {
        every.tick().await;
        match sync_once(&state, &client).await {
            Ok(n) => tracing::info!(members = n, "ladder member list synced"),
            Err(e) => tracing::warn!(error = %e, "ladder member sync failed"),
        }
    }
}

/// Whether the account may use the ladder: always when `members_only` is off, else when its
/// Discord id is in the synced member list.
pub async fn is_member(
    conn: &mut SqliteConnection,
    members_only: bool,
    allow: &[String],
    account: i64,
) -> Result<bool, sqlx::Error> {
    if !members_only {
        return Ok(true);
    }
    if !allow.is_empty() {
        let sub: Option<String> = sqlx::query_scalar("SELECT sub FROM accounts WHERE id = ?")
            .bind(account)
            .fetch_optional(&mut *conn)
            .await?;
        if sub.is_some_and(|s| allow.iter().any(|a| *a == s)) {
            return Ok(true);
        }
    }
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM accounts a JOIN ladder_members m ON m.discord_id = a.discord_id
         WHERE a.id = ?",
    )
    .bind(account)
    .fetch_optional(conn)
    .await?;
    Ok(found.is_some())
}
