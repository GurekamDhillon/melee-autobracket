//! Skins everywhere, the site's side (plan `docs/superpowers/plans/2026-12-12-skins-everywhere-site.md`;
//! interfaces in `scratch/skins-everywhere/plan-overview.md`).
//!
//! The site keeps a registry of Nucleus skins (`skins`: approved, pending, rejected), learns from
//! our clients which skin each player wore in each ladder game ([`report`]), proves the port was the
//! reporter's at ingest, and answers one question for every surface: which skin may be shown for this
//! port ([`rules::shown`]). It stores no skin files: only Nucleus ids, hashes and provenance, and
//! (behind approval and a config flag) the portraits the GPU box renders ([`portraits`]).
//!
//! Every JSON this module defines numbers ports from 1, as the `replay` crate does.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;

pub mod admin;
pub mod portraits;
pub mod report;
pub mod routes;
pub mod rules;
pub mod seed;

/// External character id of the Ice Climbers (a skin names Nana's file) and of Zelda (Sheik's file).
pub const CHAR_ICE_CLIMBERS: i64 = 14;
pub const CHAR_ZELDA: i64 = 18;
/// Highest external character id.
pub const MAX_CHARACTER: i64 = 25;
/// Highest colour (costume index) a row may carry.
pub const MAX_COLOUR: i64 = 63;

/// Whether a skin of external character `character` must name a partner file (amendment A1).
pub fn needs_partner(character: i64) -> bool {
    matches!(character, CHAR_ICE_CLIMBERS | CHAR_ZELDA)
}

/// A lowercase 64-digit hex string, or `None`.
pub fn norm_sha(s: &str) -> Option<String> {
    let s = s.trim().to_ascii_lowercase();
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

/// The skin's identity (amendment A5): the main file's hash alone, or the hex SHA-256 over the 64
/// raw bytes `main || partner`. Inputs are lowercase 64-digit hex.
pub fn skin_key(sha256: &str, partner_sha256: Option<&str>) -> String {
    let Some(p) = partner_sha256 else { return sha256.to_owned() };
    let mut raw = Vec::with_capacity(64);
    // Callers validated both as 64 hex digits.
    raw.extend(hex::decode(sha256).unwrap_or_default());
    raw.extend(hex::decode(p).unwrap_or_default());
    hex::encode(Sha256::digest(&raw))
}

/// The partner contract (amendment A1) on a skin's fields: both partner fields or neither; a Popo or
/// Zelda skin names a partner; no other fighter does.
pub fn check_partner(character: i64, partner_file: Option<i64>, partner_sha256: Option<&str>) -> Result<(), &'static str> {
    if partner_file.is_some() != partner_sha256.is_some() {
        return Err("partner_file and partner_sha256 are given together or not at all");
    }
    if needs_partner(character) != partner_file.is_some() {
        return Err(if needs_partner(character) {
            "this fighter's skin needs a partner file"
        } else {
            "only the Ice Climbers and Zelda take a partner file"
        });
    }
    Ok(())
}

/// One `skins` row.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct SkinRow {
    pub id: i64,
    pub skin_key: String,
    pub sha256: String,
    pub partner_sha256: Option<String>,
    pub partner_file: Option<i64>,
    pub nucleus_mod: i64,
    pub nucleus_file: i64,
    pub character: i64,
    pub colour: i64,
    pub title: String,
    pub author: String,
    pub page_url: String,
    pub csp_url: Option<String>,
    pub state: String,
    pub seed: i64,
    /// A portrait of this skin was rendered and is ready (the box's job is `ready`).
    pub portrait_ready: bool,
}

/// The `SELECT` list of [`SkinRow`] for table alias `a` (`skins` itself, or a join's alias).
pub fn cols(a: &str) -> String {
    format!(
        "{a}.id, {a}.skin_key, {a}.sha256, {a}.partner_sha256, {a}.partner_file, {a}.nucleus_mod, {a}.nucleus_file, \
         {a}.character, {a}.colour, {a}.title, {a}.author, {a}.page_url, {a}.csp_url, {a}.state, {a}.seed, \
         EXISTS (SELECT 1 FROM skin_portrait_jobs pj WHERE pj.skin_id = {a}.id AND pj.state = 'ready') AS portrait_ready"
    )
}

impl SkinRow {
    pub fn approved(&self) -> bool {
        self.state == "approved"
    }

    /// The row's identity in a render map (overview §2).
    pub fn map_entry(&self, port: i64, character: i64, colour: i64, why: &str) -> Value {
        json!({
            "port": port,
            "character": character,
            "colour": colour,
            "nucleus_mod": self.nucleus_mod,
            "nucleus_file": self.nucleus_file,
            "sha256": self.sha256,
            "partner_file": self.partner_file,
            "partner_sha256": self.partner_sha256,
            "why": why,
        })
    }
}

/// Bumps the approved list's version; call in the transaction that changed the approved set.
pub async fn bump_list_version(conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE skin_meta SET v = CAST(CAST(v AS INTEGER) + 1 AS TEXT) WHERE k = 'list_version'")
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// The approved list's current version.
pub async fn list_version(conn: &mut SqliteConnection) -> Result<i64, sqlx::Error> {
    let v: Option<String> = sqlx::query_scalar("SELECT v FROM skin_meta WHERE k = 'list_version'")
        .fetch_optional(&mut *conn)
        .await?;
    Ok(v.and_then(|v| v.parse().ok()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "08f1967e63c6ce97775ede11a8cf072ab6f55e3f7fec39d332b2f98912a96062";
    const B: &str = "18f1967e63c6ce97775ede11a8cf072ab6f55e3f7fec39d332b2f98912a96062";

    #[test]
    fn key_is_the_hash_or_the_hash_of_both_raw_digests() {
        assert_eq!(skin_key(A, None), A);
        let mut raw = hex::decode(A).unwrap();
        raw.extend(hex::decode(B).unwrap());
        assert_eq!(skin_key(A, Some(B)), hex::encode(Sha256::digest(&raw)));
        assert_ne!(skin_key(A, Some(B)), skin_key(B, Some(A)));
    }

    #[test]
    fn partner_contract() {
        assert!(check_partner(12, None, None).is_ok());
        assert!(check_partner(14, Some(7), Some(B)).is_ok());
        assert!(check_partner(18, Some(7), Some(B)).is_ok());
        assert!(check_partner(14, None, None).is_err(), "Popo needs a partner");
        assert!(check_partner(18, None, None).is_err(), "Zelda needs a partner");
        assert!(check_partner(10, Some(7), Some(B)).is_err(), "a partner on Fox");
        assert!(check_partner(14, Some(7), None).is_err(), "one without the other");
        assert!(check_partner(14, None, Some(B)).is_err(), "one without the other");
    }
}
