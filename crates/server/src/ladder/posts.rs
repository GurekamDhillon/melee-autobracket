//! Discord result posts: queued in `ladder_posts` with the change that caused them, sent by
//! [`run`] to the webhook in `ladder.webhook_url_file`. Short lines, no mentions.

use std::time::Duration;

use serde_json::json;
use sqlx::SqliteConnection;

use crate::state::AppState;

/// Longest post body.
const MAX_BODY: usize = 300;
/// A post is retried this many times, then left unsent.
const MAX_ATTEMPTS: i64 = 5;

/// A player- or organiser-chosen name made inert for a post: Discord markdown characters
/// backslash-escaped (no masked links, headings, spoilers or formatting) and `://` broken so a
/// name cannot become a link. Applied to each name part, never to the finished line, so the
/// site's own link in the post stays a link.
pub fn escape_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 8);
    for c in name.chars() {
        if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '>' | '<' | '#' | '-' | '[' | ']' | '(' | ')' | ':') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Queues a post (inside the caller's transaction).
pub async fn queue(conn: &mut SqliteConnection, body: &str, now: i64) -> Result<(), sqlx::Error> {
    let mut text: String = body
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_BODY)
        .collect();
    // No pings from player-chosen names.
    text = text.replace('@', "@\u{200B}");
    sqlx::query("INSERT INTO ladder_posts (body, created_at) VALUES (?, ?)")
        .bind(text)
        .bind(now)
        .execute(conn)
        .await?;
    Ok(())
}

/// Queues a post about ladder set `set_id`, unless the set is staging test data
/// ([`crate::testdata`]) or stands for a bracket set (bracket.rs: the bracket's review queue tells
/// the organisers): neither reaches the ladder's channel.
pub async fn queue_for_set(conn: &mut SqliteConnection, set_id: i64, body: &str, now: i64) -> Result<(), sqlx::Error> {
    if crate::testdata::is_test_ladder_set(conn, set_id).await? {
        return Ok(());
    }
    let bracket: Option<i64> = sqlx::query_scalar("SELECT event_id FROM ladder_sets WHERE id = ?")
        .bind(set_id)
        .fetch_optional(&mut *conn)
        .await?
        .flatten();
    if bracket.is_some() {
        return Ok(());
    }
    queue(conn, body, now).await
}

/// The webhook URL, from its file; `None` when not configured or not a webhook URL.
pub fn webhook_url(state: &AppState) -> Option<String> {
    let cfg = state.cfg.ladder.as_ref()?;
    let path = cfg.webhook_url_file.as_ref()?;
    let url = std::fs::read_to_string(path).ok()?.trim().to_string();
    if url.starts_with(&cfg.webhook_url_prefix) {
        Some(url)
    } else {
        tracing::error!("ladder webhook URL is not under webhook_url_prefix; posts not sent");
        None
    }
}

/// Sends unsent posts, oldest first. Returns how many were sent.
pub async fn send_pending(state: &AppState, client: &reqwest::Client) -> Result<usize, sqlx::Error> {
    let Some(url) = webhook_url(state) else {
        return Ok(0);
    };
    let due: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, body FROM ladder_posts WHERE sent_at IS NULL AND attempts < ? ORDER BY id LIMIT 20",
    )
    .bind(MAX_ATTEMPTS)
    .fetch_all(&state.db)
    .await?;
    let mut sent = 0;
    for (id, body) in due {
        let ok = client
            .post(&url)
            .json(&json!({"content": body, "allowed_mentions": {"parse": []}}))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        if ok {
            sqlx::query("UPDATE ladder_posts SET sent_at = ?, attempts = attempts + 1 WHERE id = ?")
                .bind(crate::db::now_unix())
                .bind(id)
                .execute(&state.db)
                .await?;
            sent += 1;
        } else {
            sqlx::query("UPDATE ladder_posts SET attempts = attempts + 1 WHERE id = ?")
                .bind(id)
                .execute(&state.db)
                .await?;
            tracing::warn!(post = id, "ladder result post failed");
            break;
        }
    }
    Ok(sent)
}

pub async fn run(state: AppState) {
    let client = reqwest::Client::new();
    let mut every = tokio::time::interval(Duration::from_secs(5));
    loop {
        every.tick().await;
        if let Err(e) = send_pending(&state, &client).await {
            tracing::warn!(error = %e, "ladder poster failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::escape_name;

    /// Security audit L8: a name cannot carry a masked link, a bare link or formatting.
    #[test]
    fn names_are_inert_in_posts() {
        assert_eq!(
            escape_name("[Claim reward](https://evil.example)"),
            r"\[Claim reward\]\(https\://evil.example\)"
        );
        assert_eq!(escape_name("# big ||spoiler|| *b* _i_ ~s~ `c` > q"), r"\# big \|\|spoiler\|\| \*b\* \_i\_ \~s\~ \`c\` \> q");
        // A backslash is escaped too, so a name ending in one cannot undo the escape after it.
        assert_eq!(escape_name(r"a\b"), r"a\\b");
        assert_eq!(escape_name("Peace"), "Peace");
    }
}
