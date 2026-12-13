//! The replay collection (spec `docs/superpowers/specs/2026-12-12-connected-moments-design.md`,
//! "Upload pipeline"): games checked against the shared filter ([`stats_engine::corpus`]) and
//! anonymised ([`anon`]) before they are kept.

pub mod anon;
