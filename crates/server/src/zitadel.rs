//! Calls to Zitadel's API with the server's own service credential (`identity.zitadel_pat_file`).
//!
//! Used for one repair: a user whose Zitadel account has a Discord IdP link but no
//! `discord_id` metadata (Zitadel's login app creates such a user when its "complete your
//! registration" form runs instead of our `idp-intent` hook's profile). The token hook then
//! finds the Discord id from the IdP link, binds it and writes the metadata back so later tokens
//! carry it. The token is never logged; request errors are logged without their URL.

use std::time::Duration;

use anyhow::Context;
use base64::Engine;
use serde_json::{json, Value};

use crate::accounts::{bind_discord, BindOutcome};
use crate::db::begin_write;
use crate::state::AppState;

const TIMEOUT: Duration = Duration::from_secs(10);

/// Zitadel's API at `base`, called with a personal access token.
pub struct ZitadelApi {
    client: reqwest::Client,
    base: String,
    /// `identity.zitadel_api_host`: sent as the `Host` header on every request.
    host: Option<String>,
    token: String,
}

impl std::fmt::Debug for ZitadelApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZitadelApi")
            .field("base", &self.base)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl ZitadelApi {
    /// The client for `[identity]`, or `None` without `zitadel_pat_file`. Reads the token file
    /// now: a configured file that cannot be read (or is empty) stops start-up.
    pub fn from_config(cfg: &crate::config::IdentityConfig) -> anyhow::Result<Option<Self>> {
        let Some(path) = &cfg.zitadel_pat_file else {
            return Ok(None);
        };
        let token = std::fs::read_to_string(path)
            .with_context(|| format!("reading identity.zitadel_pat_file {}", path.display()))?
            .trim()
            .to_string();
        if token.is_empty() {
            anyhow::bail!("identity.zitadel_pat_file {} is empty", path.display());
        }
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Some(ZitadelApi {
            client,
            base: cfg.zitadel_api_url().trim_end_matches('/').to_string(),
            host: cfg.zitadel_api_host.clone(),
            token,
        }))
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let mut req = self
            .client
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(body);
        if let Some(host) = &self.host {
            req = req.header(reqwest::header::HOST, host);
        }
        let res = req
            .send()
            .await
            .map_err(|e| format!("request failed: {}", e.without_url()))?;
        let status = res.status();
        if !status.is_success() {
            return Err(format!("Zitadel answered {status}"));
        }
        res.json()
            .await
            .map_err(|e| format!("bad answer: {}", e.without_url()))
    }

    /// The external user id of `user_id`'s link to IdP `idp_id`, if it has one
    /// (`POST /v2/users/{id}/links/_search`).
    pub async fn idp_link(&self, user_id: &str, idp_id: &str) -> Result<Option<String>, String> {
        let doc = self
            .post(
                &format!("/v2/users/{}/links/_search", path_segment(user_id)?),
                &json!({}),
            )
            .await?;
        Ok(doc
            .get("result")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|l| l.get("idpId").and_then(Value::as_str) == Some(idp_id))
            .and_then(|l| l.get("userId").and_then(Value::as_str))
            .map(str::to_string))
    }

    /// Sets one metadata entry on `user_id` (`POST /v2/users/{id}/metadata`).
    pub async fn set_metadata(&self, user_id: &str, key: &str, value: &str) -> Result<(), String> {
        let value = base64::engine::general_purpose::STANDARD.encode(value.as_bytes());
        self.post(
            &format!("/v2/users/{}/metadata", path_segment(user_id)?),
            &json!({"metadata": [{"key": key, "value": value}]}),
        )
        .await
        .map(drop)
    }
}

/// Zitadel ids are digits (and the odd letter); anything else is not sent in a path.
fn path_segment(id: &str) -> Result<&str, String> {
    if !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Ok(id)
    } else {
        Err("unexpected user id".into())
    }
}

/// Whether `id` may be sent as a path segment.
pub fn path_ok(id: &str) -> bool {
    path_segment(id).is_ok()
}

/// A Discord user id: 1 to 20 digits.
pub fn is_discord_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

/// Binds `sub`'s Discord id from its Discord IdP link and writes the `discord_id` metadata back.
/// Does nothing when the account already has a Discord id. Errors are logged only.
pub async fn repair_discord_binding(state: AppState, sub: String) {
    let (Some(api), Some(cfg)) = (state.zitadel.as_deref(), state.cfg.identity.as_ref()) else {
        return;
    };
    let bound: Result<Option<Option<String>>, sqlx::Error> =
        sqlx::query_scalar("SELECT discord_id FROM accounts WHERE sub = ?")
            .bind(&sub)
            .fetch_optional(&state.db)
            .await;
    match bound {
        Ok(Some(Some(_))) => return,
        Ok(_) => {}
        Err(e) => {
            tracing::warn!(error = %e, "discord repair: reading the account failed");
            return;
        }
    }
    let discord = match api.idp_link(&sub, &cfg.discord_idp_id).await {
        Ok(Some(d)) if is_discord_id(&d) => d,
        Ok(Some(_)) => {
            tracing::warn!("discord repair: the Discord link's user id is not a Discord id");
            return;
        }
        Ok(None) => {
            tracing::info!("discord repair: the user has no Discord link");
            return;
        }
        Err(e) => {
            tracing::warn!(error = %e, "discord repair: listing the user's IdP links failed");
            return;
        }
    };
    let outcome = async {
        let mut tx = begin_write(&state.db).await?;
        let outcome = bind_discord(&mut tx, &sub, &discord).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(outcome)
    }
    .await;
    match outcome {
        Ok(BindOutcome::Conflict) => {
            tracing::warn!("discord repair: not bound, conflicts with another binding");
            return;
        }
        Ok(_) => tracing::info!("discord repair: discord id bound from the IdP link"),
        Err(e) => {
            tracing::warn!(error = %e, "discord repair: binding the discord id failed");
            return;
        }
    }
    if let Err(e) = api.set_metadata(&sub, "discord_id", &discord).await {
        tracing::warn!(error = %e, "discord repair: writing the discord_id metadata failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A Zitadel stand-in that records the `Host` header of each request.
    async fn serve() -> (String, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        let app = axum::Router::new().route(
            "/v2/users/{id}/links/_search",
            axum::routing::post(move |headers: axum::http::HeaderMap| {
                let seen = seen2.clone();
                async move {
                    let host = headers["host"].to_str().unwrap().to_string();
                    seen.lock().unwrap().push(host);
                    axum::Json(json!({"result": [{"idpId": "idp", "userId": "123"}]}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), seen)
    }

    fn api(base: String, host: Option<&str>) -> ZitadelApi {
        ZitadelApi {
            client: reqwest::Client::new(),
            base,
            host: host.map(str::to_string),
            token: "t".into(),
        }
    }

    #[tokio::test]
    async fn the_configured_host_header_is_sent() {
        let (base, seen) = serve().await;
        let found = api(base.clone(), Some("auth.example.org")).idp_link("42", "idp").await;
        assert_eq!(found, Ok(Some("123".to_string())));
        assert_eq!(*seen.lock().unwrap(), ["auth.example.org"]);
        // Unset: the client's own Host (the URL's authority) goes out.
        seen.lock().unwrap().clear();
        api(base.clone(), None).idp_link("42", "idp").await.unwrap();
        assert_eq!(seen.lock().unwrap()[0], base.trim_start_matches("http://"));
    }
}
