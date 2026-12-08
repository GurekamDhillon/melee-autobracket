//! Move cards, whiff cards, moment (dusk) cards and hex badges as pictures
//! (docs/superpowers/specs/2026-12-07-move-cards-design.md, part 3): a port of the private badge
//! pipeline's look (`badge-pipeline/cards.py` and `render.py`) to the server's card renderer.
//!
//! Each face is one SVG (rasterised with resvg and the site's own fonts, like `crate::cards`):
//! the frame (tiers I–V, the shine frame, the dusk frame), the sun, the floor grid, the stage's
//! outline, the sparkline of the season's events, the impact burst (hits) or the miss streak
//! (whiffs), the stats. The figure is only ever a silhouette file of the art pack
//! (`badges/<character>/<move>.svg`, `badges/<character>/<move>-whiff.svg`,
//! `badges/any/<move>.svg`, `moments/<id>.svg`), tinted with the player's costume colour, with
//! the pipeline's rim and halo; without one, the pipeline's grey placeholder. Nothing here draws
//! character art. Text is labels and numbers only.
//!
//! The faces share `crate::cards`'s cache, ETags and render slots.

use std::f64::consts::PI;
use std::fmt::Write as _;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;

use crate::recap::image::{esc, DISP};
use crate::routes::ApiError;
use crate::state::AppState;

/// A card's size: the player cards' (400×560), drawn on the pipeline's 300×420 card.
pub const W: u32 = 400;
pub const H: u32 = 560;
/// A badge's size.
pub const BADGE_PX: u32 = 256;

// ---- the catalog -------------------------------------------------------------------------------

/// The catalog's characters, by external character id (0..25).
pub const CHARACTERS: [&str; 26] = [
    "falcon",
    "dk",
    "fox",
    "gw",
    "kirby",
    "bowser",
    "link",
    "luigi",
    "mario",
    "marth",
    "mewtwo",
    "ness",
    "peach",
    "pikachu",
    "ics",
    "jigglypuff",
    "samus",
    "yoshi",
    "zelda",
    "sheik",
    "falco",
    "younglink",
    "drmario",
    "roy",
    "pichu",
    "ganon",
];

/// What a move's props look like (`render.py` `family_props`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Move,
    Knee,
    Shine,
    Ledge,
    Tech,
}

/// One catalog move (`catalog.json`): its card name, card code prefix, the unit of its values
/// and the whiff card's name (`whiffs`; generic moves: "<card> Whiff").
struct MoveInfo {
    mv: &'static str,
    card: &'static str,
    code: &'static str,
    unit: &'static str,
    family: Family,
    whiff: Option<&'static str>,
}

const fn m(mv: &'static str, card: &'static str, code: &'static str) -> MoveInfo {
    MoveInfo {
        mv,
        card,
        code,
        unit: "%",
        family: Family::Move,
        whiff: None,
    }
}

const MOVES: [MoveInfo; 22] = [
    m("jab", "Jab", "JB"),
    m("ftilt", "Ftilt", "FT"),
    m("utilt", "Utilt", "UT"),
    m("dtilt", "Dtilt", "DT"),
    m("dash_attack", "Dash Attack", "DA"),
    m("fsmash", "Fsmash", "FS"),
    m("usmash", "Usmash", "US"),
    m("dsmash", "Dsmash", "DS"),
    m("nair", "Nair", "NA"),
    m("fair", "Fair", "FA"),
    m("bair", "Bair", "BA"),
    m("uair", "Uair", "UA"),
    m("dair", "Dair", "DR"),
    m("grab", "Grab", "GR"),
    m("neutral_b", "Neutral B", "NB"),
    m("side_b", "Side B", "SB"),
    m("up_b", "Up B", "UB"),
    m("down_b", "Down B", "DB"),
    MoveInfo {
        mv: "knee",
        card: "Knee Knight",
        code: "KN",
        unit: "%",
        family: Family::Knee,
        whiff: Some("Knee Whiff"),
    },
    MoveInfo {
        mv: "shine",
        card: "Shine Squire",
        code: "SH",
        unit: "%",
        family: Family::Shine,
        whiff: Some("Shine Whiff"),
    },
    MoveInfo {
        mv: "ledgedash",
        card: "Ledge Lurker",
        code: "LD",
        unit: "f",
        family: Family::Ledge,
        whiff: Some("Ledge Slip"),
    },
    MoveInfo {
        mv: "tech",
        card: "Tech Reader",
        code: "TR",
        unit: "",
        family: Family::Tech,
        whiff: Some("Missed Tech"),
    },
];

const fn p(mv: &'static str, card: &'static str, code: &'static str) -> MoveInfo {
    m(mv, card, code)
}

/// Character-only cards. Projectiles: the art is the projectile, not the fighter, and the numbers
/// are the source move's. Tether grabs (the grab's numbers) and Z-airs (their own).
/// `(character, source move, card)`; the card's name takes the move's place in the routes and the
/// art pack's paths.
const PROJECTILES: &[(&str, &str, MoveInfo)] = &[
    ("fox", "neutral_b", p("laser", "Laser", "LS")),
    ("falco", "neutral_b", p("laser", "Laser", "LS")),
    ("samus", "neutral_b", p("charge_shot", "Charge Shot", "CS")),
    ("samus", "side_b", p("missile", "Missile", "MS")),
    ("samus", "down_b", p("bomb", "Bomb", "BM")),
    ("link", "neutral_b", p("arrow", "Arrow", "AR")),
    ("link", "side_b", p("boomerang", "Boomerang", "BR")),
    ("link", "down_b", p("bomb", "Bomb", "BM")),
    ("younglink", "neutral_b", p("arrow", "Arrow", "AR")),
    ("younglink", "side_b", p("boomerang", "Boomerang", "BR")),
    ("younglink", "down_b", p("bomb", "Bomb", "BM")),
    ("peach", "down_b", p("turnip", "Turnip", "TN")),
    ("ness", "side_b", p("pk_fire", "PK Fire", "PF")),
    ("ness", "neutral_b", p("pk_flash", "PK Flash", "PK")),
    ("ness", "up_b", p("pk_thunder", "PK Thunder", "PT")),
    ("mario", "neutral_b", p("fireball", "Fireball", "FB")),
    ("drmario", "neutral_b", p("pill", "Megavitamin", "MV")),
    ("luigi", "neutral_b", p("fireball", "Fireball", "FB")),
    (
        "pikachu",
        "neutral_b",
        p("thunder_jolt", "Thunder Jolt", "TJ"),
    ),
    (
        "pichu",
        "neutral_b",
        p("thunder_jolt", "Thunder Jolt", "TJ"),
    ),
    ("gw", "neutral_b", p("chef", "Chef", "CF")),
    ("mewtwo", "neutral_b", p("shadow_ball", "Shadow Ball", "SB")),
    ("yoshi", "up_b", p("egg", "Egg Throw", "EG")),
    ("zelda", "side_b", p("dins_fire", "Din's Fire", "DF")),
    ("sheik", "neutral_b", p("needles", "Needles", "ND")),
    ("ics", "neutral_b", p("ice_shot", "Ice Shot", "IS")),
    // tether grabs (from the grab) and Z-airs (their own move)
    ("link", "grab", p("hookshot", "Hookshot", "HS")),
    ("younglink", "grab", p("hookshot", "Hookshot", "HS")),
    ("samus", "grab", p("grapple_beam", "Grapple Beam", "GB")),
    ("link", "zair", p("zair", "Z-Air", "ZA")),
    ("younglink", "zair", p("zair", "Z-Air", "ZA")),
    ("samus", "zair", p("zair", "Z-Air", "ZA")),
];

/// `character`'s card for `mv` (a move, or one of their projectiles).
fn info_of(character: &str, mv: &str) -> Option<&'static MoveInfo> {
    PROJECTILES
        .iter()
        .find(|(c, _, i)| *c == character && i.mv == mv)
        .map(|(_, _, i)| i)
        .or_else(|| MOVES.iter().find(|i| i.mv == mv))
}

fn move_info(mv: &str) -> Option<&'static MoveInfo> {
    MOVES.iter().find(|i| i.mv == mv)
}

/// Whether `s` is a catalog character.
pub fn is_character(s: &str) -> bool {
    CHARACTERS.contains(&s)
}

/// Whether `s` is a catalog move or projectile.
pub fn is_move(s: &str) -> bool {
    move_info(s).is_some() || PROJECTILES.iter().any(|(_, _, i)| i.mv == s)
}

/// The move whose numbers a projectile card of `character` shows (`None`: not their projectile).
pub fn projectile_source(character: &str, projectile: &str) -> Option<&'static str> {
    PROJECTILES
        .iter()
        .find(|(c, _, i)| *c == character && i.mv == projectile)
        .map(|(_, s, _)| *s)
}

/// The projectile and tether cards of `character` whose numbers are `source`'s (`laser` for
/// Fox's `neutral_b`, `hookshot` for Link's `grab`).
pub fn projectiles_of(character: &str, source: &str) -> Vec<&'static str> {
    PROJECTILES
        .iter()
        .filter(|(c, s, _)| *c == character && *s == source)
        .map(|(_, _, i)| i.mv)
        .collect()
}

/// The name a card shows: the move's card name (`Knee Knight`), or for a whiff card its whiff name.
pub fn card_title(character: &str, mv: &str, whiff: bool) -> Option<String> {
    let info = info_of(character, mv)?;
    Some(match info.whiff {
        _ if !whiff => info.card.to_owned(),
        Some(w) => w.to_owned(),
        None => format!("{} Whiff", info.card),
    })
}

/// Whether `character` can earn `mv`: the knee is Falcon's (it replaces his fair), the shine
/// Fox's and Falco's (it replaces their down_b); every other move any fighter's.
pub fn can_earn(character: &str, mv: &str) -> bool {
    is_character(character)
        && match mv {
            "knee" => character == "falcon",
            "shine" => matches!(character, "fox" | "falco"),
            "fair" => character != "falcon",
            "down_b" => !matches!(character, "fox" | "falco"),
            _ => move_info(mv).is_some() || projectile_source(character, mv).is_some(),
        }
}

/// The colour slots' tints (`catalog.json` `slot_colours`), by costume.
const SLOT_COLOURS: [&str; 6] = [
    "#a9b4c8", "#ff5d5d", "#3fcf8e", "#f2f5fb", "#4f8dff", "#55627d",
];

/// The tint of `costume`'s colour slot.
pub fn slot_colour(costume: i64) -> &'static str {
    usize::try_from(costume)
        .ok()
        .and_then(|c| SLOT_COLOURS.get(c))
        .copied()
        .unwrap_or(SLOT_COLOURS[0])
}

// ---- the inputs --------------------------------------------------------------------------------

/// A player's season with one move: the shape of `moves::PlayerMove` (design part 2).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MoveFace {
    pub account: i64,
    pub season: i64,
    pub character: String,
    pub mv: String,
    pub hits: u32,
    pub whiffs: u32,
    pub kills: u32,
    /// The hit values in order (last 40); `kill_idx` indexes into them.
    pub vals: Vec<f32>,
    pub kill_idx: Vec<u32>,
    /// The whiff values (last 40), the longest run of whiffs in a row.
    pub whiff_vals: Vec<f32>,
    pub whiff_streak: u32,
    /// The median launch angle of the hits, degrees (0 forward, 90 up).
    pub angle: f32,
    /// The highest hit value (ledgedash: the lowest).
    pub best: f32,
    pub holds: bool,
    pub share: f32,
    /// 1..=5 (I–V).
    pub tier: u8,
    pub shine: bool,
}

/// Which silhouette of a move: the fighter with the move's effect (`<move>.svg`), the fighter
/// alone (`<move>-bare.svg`), or the effect alone (`<move>-fx.svg`, e.g. an "invisible shine").
/// A missing variant falls back to the plain file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Variant {
    #[default]
    Full,
    Bare,
    Fx,
}

impl Variant {
    fn suffix(self) -> &'static str {
        match self {
            Variant::Full => "",
            Variant::Bare => "-bare",
            Variant::Fx => "-fx",
        }
    }
}

/// What a face shows besides the move: the player, the costume played (its colour slot tints
/// the figure), the stage (its outline), the season, and which silhouette.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FaceCtx {
    pub variant: Variant,
    pub name: String,
    pub costume: i64,
    /// External stage id.
    pub stage: i64,
    pub season_name: String,
    /// The season's number (1 for the first).
    pub season_no: i64,
}

/// One moment: a kill hit at a new best, a 1-of-1 card (`card_moments`, design part 5).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moment {
    pub id: i64,
    /// The game frame of the hit.
    pub frame: i64,
    /// The opponent's % when it landed.
    pub value: f32,
    pub kill: bool,
}

/// Which card.
#[derive(Clone, Debug, PartialEq)]
pub enum CardKind {
    /// The move connecting: the impact burst, hits and kills (cards.py `hit`).
    Hit,
    /// The move missing: the miss streak, whiffs and the streak (cards.py `whiff`).
    Whiff,
    /// One moment, on the dusk frame (cards.py `dusk`).
    Moment(Moment),
}

// ---- the silhouette ----------------------------------------------------------------------------

/// A silhouette file of the art pack (SILHOUETTE-SPEC.md): a square viewBox (1024), its paths,
/// and the top-level `<circle id="impact">`.
#[derive(Clone, Debug, PartialEq)]
pub struct Silhouette {
    /// `(d, fill-rule)` of each path.
    paths: Vec<(String, Option<String>)>,
    /// The `id="fx"` paths: the move's effect (the shine's hexagon, a hookshot), drawn over the
    /// figure in a second colour so it shows inside the silhouette.
    fx: Vec<(String, Option<String>)>,
    view: (f64, f64, f64, f64),
    /// The impact point as fractions of the square canvas.
    anchor: (f64, f64),
}

/// The attributes of the tag starting at `tag` (after its name), up to its `>`.
fn attrs(tag: &str) -> Vec<(&str, &str)> {
    let end = tag.find('>').unwrap_or(tag.len());
    let mut s = &tag[..end];
    let mut out = Vec::new();
    while let Some(eq) = s.find('=') {
        let name = s[..eq]
            .trim()
            .rsplit(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("");
        let rest = s[eq + 1..].trim_start();
        let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            break;
        };
        let Some(close) = rest[1..].find(q) else {
            break;
        };
        out.push((name, &rest[1..1 + close]));
        s = &rest[close + 2..];
    }
    out
}

fn num(v: &str) -> Option<f64> {
    let t = v.trim().trim_end_matches("px");
    t.parse().ok().filter(|n: &f64| n.is_finite())
}

impl Silhouette {
    /// Reads a silhouette file; `None` when it has no usable path (then the placeholder).
    pub fn parse(svg: &str) -> Option<Silhouette> {
        let root = svg.find("<svg")?;
        let ra = attrs(&svg[root + 4..]);
        let get = |k: &str| ra.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
        let view = match get("viewBox") {
            Some(vb) => {
                let v: Vec<f64> = vb
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|s| !s.is_empty())
                    .filter_map(num)
                    .collect();
                match v[..] {
                    [x, y, w, h] if w > 0.0 && h > 0.0 => (x, y, w, h),
                    _ => return None,
                }
            }
            None => match (get("width").and_then(num), get("height").and_then(num)) {
                (Some(w), Some(h)) if w > 0.0 && h > 0.0 => (0.0, 0.0, w, h),
                _ => (0.0, 0.0, 1024.0, 1024.0),
            },
        };
        let ok_d = |d: &str| {
            !d.is_empty()
                && d.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" .,-+\n\r\t".contains(&b))
        };
        let mut paths = Vec::new();
        let mut fx = Vec::new();
        let mut anchor = None;
        let body = &svg[root..];
        for (i, _) in body.match_indices('<') {
            let tag = &body[i + 1..];
            if let Some(rest) = tag
                .strip_prefix("path")
                .filter(|r| r.starts_with(|c: char| c.is_whitespace()))
            {
                let a = attrs(rest);
                let d = a.iter().find(|(n, _)| *n == "d").map(|(_, v)| *v);
                if let Some(d) = d.filter(|d| ok_d(d)) {
                    let rule = a
                        .iter()
                        .find(|(n, _)| *n == "fill-rule")
                        .map(|(_, v)| *v)
                        .filter(|v| matches!(*v, "evenodd" | "nonzero"));
                    let is_fx = a.iter().any(|(n, v)| *n == "id" && *v == "fx");
                    if is_fx { &mut fx } else { &mut paths }.push((d.to_owned(), rule.map(str::to_owned)));
                }
            } else if let Some(rest) = tag
                .strip_prefix("circle")
                .filter(|r| r.starts_with(|c: char| c.is_whitespace()))
            {
                let a = attrs(rest);
                let g = |k: &str| a.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
                if g("id") == Some("impact") {
                    if let (Some(cx), Some(cy)) = (g("cx").and_then(num), g("cy").and_then(num)) {
                        anchor = Some(fit(cx, cy, view));
                    }
                }
            }
        }
        if paths.is_empty() {
            return None;
        }
        let mut s = Silhouette {
            paths,
            fx,
            view,
            anchor: (0.5, 0.5),
        };
        s.anchor = anchor
            .filter(|(x, y)| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y))
            .unwrap_or_else(|| s.front_top());
        Some(s)
    }

    /// Without an impact point: the front-top of the shape (its right edge, 30% down), as the
    /// pipeline guesses it.
    fn front_top(&self) -> (f64, f64) {
        let (vx, vy, vw, vh) = self.view;
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{vw}" height="{vh}" viewBox="{vx} {vy} {vw} {vh}">{}</svg>"#,
            self.paths_svg()
        );
        let bb = usvg::Tree::from_str(&svg, &usvg::Options::default())
            .ok()
            .and_then(|t| t.root().abs_bounding_box());
        match bb {
            Some(r) => fit(
                f64::from(r.right()) + vx,
                f64::from(r.top()) + vy + f64::from(r.height()) * 0.3,
                self.view,
            ),
            None => (0.75, 0.4),
        }
    }

    fn paths_svg(&self) -> String {
        Self::svg_of(&self.paths)
    }

    fn svg_of(paths: &[(String, Option<String>)]) -> String {
        let mut s = String::new();
        for (d, rule) in paths {
            let rule = rule
                .as_deref()
                .map(|r| format!(r#" fill-rule="{r}""#))
                .unwrap_or_default();
            let _ = write!(s, r##"<path d="{d}" fill="#000"{rule}/>"##);
        }
        s
    }

    /// The paths fitted into a `size` square at the origin (as `preserveAspectRatio` meet).
    /// The box around every point of the paths (absolute commands, as the pipeline writes
    /// them): `(x0, y0, x1, y1)`; `None` without any.
    fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let mut b: Option<(f64, f64, f64, f64)> = None;
        for (d, _) in self.paths.iter().chain(&self.fx) {
            let nums: Vec<f64> = d
                .split(|c: char| c.is_ascii_alphabetic() || c.is_whitespace() || c == ',')
                .filter(|t| !t.is_empty())
                .filter_map(|t| t.parse().ok())
                .collect();
            for p in nums.chunks_exact(2) {
                let (x, y) = (p[0], p[1]);
                b = Some(match b {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
        b
    }

    /// The same silhouette with its view cropped square around the figure (feet on the view's
    /// bottom), so a small pose fills the card; at most [`FIT_MAX`] times larger.
    pub fn fitted(&self) -> Silhouette {
        let Some((x0, y0, x1, y1)) = self.bounds() else { return self.clone() };
        let (vx, vy, vw, vh) = self.view;
        let side = ((x1 - x0).max(y1 - y0) * 1.1).max(vw.max(vh) / FIT_MAX);
        let (nx, ny) = ((x0 + x1) / 2.0 - side / 2.0, y1 + side * 0.03 - side);
        let ax = (vx + self.anchor.0 * vw - nx) / side;
        let ay = (vy + self.anchor.1 * vh - ny) / side;
        Silhouette { view: (nx, ny, side, side), anchor: (ax, ay), ..self.clone() }
    }

    fn group(&self, size: f64) -> String {
        self.group_of(size, &self.paths_svg())
    }

    /// The effect paths, fitted like [`Self::group`]; empty without any.
    fn fx_group(&self, size: f64) -> String {
        if self.fx.is_empty() {
            return String::new();
        }
        self.group_of(size, &Self::svg_of(&self.fx))
    }

    fn group_of(&self, size: f64, inner: &str) -> String {
        let (vx, vy, vw, vh) = self.view;
        let s = (size / vw).min(size / vh);
        let (ox, oy) = ((size - vw * s) / 2.0, (size - vh * s) / 2.0);
        format!(
            r#"<g transform="translate({ox:.3} {oy:.3}) scale({s:.6}) translate({} {})">{inner}</g>"#,
            -vx,
            -vy,
        )
    }
}

/// `(x, y)` of a viewBox as fractions of the square canvas it is fitted into.
fn fit(x: f64, y: f64, (vx, vy, vw, vh): (f64, f64, f64, f64)) -> (f64, f64) {
    let c = 1024.0;
    let s = (c / vw).min(c / vh);
    let (ox, oy) = ((c - vw * s) / 2.0, (c - vh * s) / 2.0);
    ((ox + (x - vx) * s) / c, (oy + (y - vy) * s) / c)
}

// ---- the pipeline's drawing (render.py) --------------------------------------------------------

const TIERC: [&str; 6] = [
    "#8fb3ff", "#8a93a6", "#6fc3a8", "#8fb3ff", "#c08cff", "#ffd27a",
];
const INK: &str = "#0b0714";
const ROM: [&str; 6] = ["", "I", "II", "III", "IV", "V"];
const FONT_DISPLAY: &str = r#"font-family="'Barlow Condensed'" font-weight="700""#;
const FONT_MONO: &str = r#"font-family="'Hasklig'" font-weight="500""#;
const FONT_SANS: &str = r#"font-family="'Inter'" font-weight="600""#;
/// The pipeline's italic display numbers: the embedded Barlow has no italic face, so a slant.
const SLANT: &str = "skewX(-12)";

fn fnv1a(s: &str) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for ch in s.chars() {
        h ^= ch as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// The mockup's seeded generator (mulberry32).
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let a = self.0;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

fn f1(v: f64) -> String {
    format!("{v:.1}")
}

fn rgb(hex: &str) -> [f64; 3] {
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    [
        f64::from(n >> 16),
        f64::from((n >> 8) & 255),
        f64::from(n & 255),
    ]
}

fn hex(c: [f64; 3]) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        c[0].round().clamp(0.0, 255.0) as u8,
        c[1].round().clamp(0.0, 255.0) as u8,
        c[2].round().clamp(0.0, 255.0) as u8
    )
}

/// Lighter (k > 0) or darker (k < 0).
fn shade(col: &str, k: f64) -> String {
    hex(rgb(col).map(|v| {
        if k < 0.0 {
            v * (1.0 + k)
        } else {
            v + (255.0 - v) * k
        }
    }))
}

/// `k` of `a`, the rest `b` (CSS color-mix).
fn mix(a: &str, b: &str, k: f64) -> String {
    let (a, b) = (rgb(a), rgb(b));
    hex([0, 1, 2].map(|i| a[i] * k + b[i] * (1.0 - k)))
}

/// The pipeline's stage keys by external stage id; anything else is drawn as Final Destination.
fn stage_key(stage: i64) -> &'static str {
    match stage {
        2 => "FOD",
        3 => "PS",
        8 => "YS",
        28 => "DL",
        31 => "BF",
        _ => "FD",
    }
}

fn stage_svg(stage: i64, rim: &str, quiet: bool) -> String {
    let (main, plats): (&str, &[(f64, f64, f64)]) = match stage_key(stage) {
        "BF" => (
            "M44 158 H156 L148 166 L122 180 H78 L52 166 Z",
            &[
                (56.0, 141.0, 30.0),
                (114.0, 141.0, 30.0),
                (85.0, 125.0, 30.0),
            ],
        ),
        "YS" => (
            "M38 156 L50 160 H150 L162 156 L156 170 H44 Z",
            &[
                (58.0, 143.0, 28.0),
                (114.0, 143.0, 28.0),
                (86.0, 131.0, 28.0),
            ],
        ),
        "DL" => (
            "M36 160 H164 L146 178 H54 Z",
            &[
                (54.0, 138.0, 30.0),
                (116.0, 138.0, 30.0),
                (85.0, 118.0, 30.0),
            ],
        ),
        "FOD" => (
            "M48 160 H152 L140 176 H60 Z",
            &[
                (60.0, 143.0, 24.0),
                (116.0, 140.0, 24.0),
                (88.0, 127.0, 24.0),
            ],
        ),
        "PS" => (
            "M28 160 H172 L168 168 H140 L132 182 H68 L60 168 H32 Z",
            &[(62.0, 144.0, 26.0), (112.0, 144.0, 26.0)],
        ),
        _ => ("M30 160 H170 L158 170 L126 186 H74 L42 170 Z", &[]),
    };
    let op = if quiet { r#" opacity=".25""# } else { "" };
    let mut s = format!(r#"<path d="{main}" fill="{INK}" stroke="{rim}" stroke-width="1.2"/>"#);
    for (x, y, w) in plats {
        let _ = write!(
            s,
            r#"<rect x="{x}" y="{y}" width="{w}" height="3.2" fill="{rim}"{op}/>"#
        );
    }
    s
}

/// The impact burst at `(x, y)`, along `ang` degrees.
fn rays(x: f64, y: f64, ang: f64, tc: &str, n: usize, length: f64) -> String {
    let a = -ang * PI / 180.0;
    let (mut under, mut over) = (String::new(), String::new());
    let half = (n as f64 - 1.0) / 2.0;
    for i in 0..n {
        let s = (i as f64 - half) * 0.26;
        let ln = length * (1.0 - s.abs() * 1.1);
        let (ca, sa) = ((a + s).cos(), (a + s).sin());
        let d = format!(
            "M{} {} L{} {}",
            f1(x + ca * 5.0),
            f1(y + sa * 5.0),
            f1(x + ca * ln),
            f1(y + sa * ln)
        );
        let _ = write!(
            under,
            r#"<path d="{d}" stroke="{INK}" stroke-width="4.4" stroke-linecap="round"/>"#
        );
        let mid = (i as f64 - half).abs() < 1e-9;
        let _ = write!(
            over,
            r##"<path d="{d}" stroke="{}" stroke-width="{}" stroke-linecap="round"/>"##,
            if mid { "#fff" } else { tc },
            if mid { 2.6 } else { 1.8 }
        );
    }
    let star = format!(
        r##"<path transform="translate({} {}) rotate({})" d="M0 -7 2 -2 9 0 2 2 0 7 -2 2 -7 0 -2 -2Z" fill="#fff" stroke="{tc}" stroke-width="1"/>"##,
        f1(x),
        f1(y),
        -ang
    );
    format!(r#"<g opacity=".45">{under}</g>{over}{star}"#)
}

/// The whiff mark: dashed speed lines past the reach point into an empty dashed ring, shortened
/// so the ring stays inside the figure's box.
fn miss_streak(x: f64, y: f64, ang: f64, tc: &str, length: f64) -> String {
    let (bx, pad) = (94.0, 9.0);
    let a = -ang * PI / 180.0;
    let (ca, sa) = (a.cos(), a.sin());
    let mut length = length;
    while length > 12.0 {
        let (rx, ry) = (x + ca * (length + 3.0), y + sa * (length + 3.0));
        if (pad..=bx - pad).contains(&rx) && (pad..=bx - pad).contains(&ry) {
            break;
        }
        length -= 1.0;
    }
    let (px, py) = (-sa, ca);
    let (mut under, mut over) = (String::new(), String::new());
    for off in [-4.2, 0.0, 4.2] {
        let ln = length * if off == 0.0 { 1.0 } else { 0.78 };
        let (x0, y0) = (x + px * off - ca * 6.0, y + py * off - sa * 6.0);
        let d = format!(
            "M{} {} L{} {}",
            f1(x0),
            f1(y0),
            f1(x0 + ca * ln),
            f1(y0 + sa * ln)
        );
        let _ = write!(
            under,
            r#"<path d="{d}" stroke="{INK}" stroke-width="3.6" stroke-linecap="round" stroke-dasharray="5 3.5"/>"#
        );
        let _ = write!(
            over,
            r##"<path d="{d}" stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-dasharray="5 3.5" opacity="{}"/>"##,
            if off == 0.0 { "#fff" } else { tc },
            if off == 0.0 { 2.0 } else { 1.4 },
            if off == 0.0 { 0.95 } else { 0.75 }
        );
    }
    let (rx, ry) = (f1(x + ca * (length + 3.0)), f1(y + sa * (length + 3.0)));
    format!(
        r##"<g opacity=".5">{under}</g>{over}<circle cx="{rx}" cy="{ry}" r="6.5" fill="none" stroke="{INK}" stroke-width="3.4" opacity=".5"/><circle cx="{rx}" cy="{ry}" r="6.5" fill="none" stroke="#fff" stroke-width="1.3" stroke-dasharray="2.4 2"/>"##
    )
}

fn hex_path(cx: f64, cy: f64, rad: f64, rot: f64) -> String {
    let pts: Vec<String> = (0..6)
        .map(|i| {
            let t = (f64::from(i) * 60.0 + 30.0 + rot) * PI / 180.0;
            format!("{} {}", f1(cx + rad * t.cos()), f1(cy + rad * t.sin()))
        })
        .collect();
    format!("M{}Z", pts.join(" L"))
}

/// The chrome and sun gradients.
fn gradient_defs() -> &'static str {
    r##"<linearGradient id="chrome" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fbfdff"/><stop offset=".14" stop-color="#d9e2f7"/><stop offset=".31" stop-color="#aab9dc"/><stop offset=".44" stop-color="#5f6b97"/><stop offset=".495" stop-color="#171b32"/><stop offset=".505" stop-color="#ffffff"/><stop offset=".56" stop-color="#d0d8ee"/><stop offset=".7" stop-color="#68759f"/><stop offset=".85" stop-color="#aab5d4"/><stop offset="1" stop-color="#eef3ff"/></linearGradient><linearGradient id="sun" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ffe08a"/><stop offset=".45" stop-color="#ff8a5c"/><stop offset="1" stop-color="#f54171"/></linearGradient>"##
}

/// Fills the shape with the slot colour, with a dark rim, a light edge, and a light halo for dark
/// slots.
fn tint_filter(col: &str) -> String {
    let hi = shade(col, 0.55);
    let dark = rgb(col).iter().sum::<f64>() < 330.0;
    let (halo, merge_halo) = if dark {
        (
            r##"<feMorphology in="SourceAlpha" operator="dilate" radius="2.8" result="d2"/><feFlood flood-color="#e9edf5" flood-opacity=".9"/><feComposite in2="d2" operator="in" result="halo"/>"##,
            r#"<feMergeNode in="halo"/>"#,
        )
    } else {
        ("", "")
    };
    format!(
        r#"<filter id="fx" x="-12%" y="-12%" width="124%" height="124%" color-interpolation-filters="sRGB"><feMorphology in="SourceAlpha" operator="dilate" radius="1.2" result="d1"/><feFlood flood-color="{INK}"/><feComposite in2="d1" operator="in" result="rim"/><feFlood flood-color="{FX_COLOUR}"/><feComposite in2="SourceAlpha" operator="in" result="fill"/><feMerge><feMergeNode in="rim"/><feMergeNode in="fill"/></feMerge></filter><filter id="t" x="-12%" y="-12%" width="124%" height="124%" color-interpolation-filters="sRGB">{halo}<feMorphology in="SourceAlpha" operator="dilate" radius="1.7" result="d1"/><feFlood flood-color="{INK}"/><feComposite in2="d1" operator="in" result="rim"/><feFlood flood-color="{col}"/><feComposite in2="SourceAlpha" operator="in" result="fill"/><feOffset in="SourceAlpha" dx="1.3" dy="1.5" result="off"/><feComposite in="SourceAlpha" in2="off" operator="out" result="edge"/><feFlood flood-color="{hi}" flood-opacity=".6"/><feComposite in2="edge" operator="in" result="sheen"/><feMerge>{merge_halo}<feMergeNode in="rim"/><feMergeNode in="fill"/><feMergeNode in="sheen"/></feMerge></filter>"#
    )
}

/// The move's abstract props, behind and in front of the figure (its 94 box at the origin).
fn family_props(fam: Family, r: &mut Rng, tc: &str) -> (String, String) {
    let size = 94.0;
    let (cx, ground) = (size / 2.0, size * 960.0 / 1024.0);
    let (mut back, mut front) = (String::new(), String::new());
    match fam {
        Family::Knee => {
            for i in 0..4 {
                let yy = size * 0.22 + f64::from(i) * 13.0 + r.next() * 4.0;
                let (x0, x1) = (-8.0 + r.next() * 8.0, 18.0 - f64::from(i) * 3.0);
                let d = format!("M{} {} H{}", f1(x0), f1(yy), f1(x1));
                let _ = write!(
                    back,
                    r##"<path d="{d}" stroke="{INK}" stroke-width="3.4" stroke-linecap="round" opacity=".45"/><path d="{d}" stroke="#fff" stroke-width="1.6" stroke-linecap="round" opacity="{:.2}"/>"##,
                    0.55 + f64::from(i) * 0.12
                );
            }
        }
        Family::Shine => {
            let (rot, sy) = (r.next() * 30.0, size * 0.56);
            let _ = write!(
                back,
                r#"<path d="{0}" fill="none" stroke="{INK}" stroke-width="4" opacity=".5"/><path d="{0}" fill="rgba(158,240,255,.12)" stroke="url(#chrome)" stroke-width="2.4"/><path d="{1}" fill="none" stroke="{tc}" stroke-width="1.2"/>"#,
                hex_path(cx, sy, 36.0, rot),
                hex_path(cx, sy, 32.0, rot)
            );
            let _ = write!(
                front,
                r#"<path d="{}" fill="none" stroke="{tc}" stroke-width="1" stroke-dasharray="3 4" opacity=".6"/>"#,
                hex_path(cx, sy, 41.0, rot)
            );
        }
        Family::Ledge => {
            let lx = 4.0 + r.next() * 6.0;
            let _ = write!(
                back,
                r#"<path d="M{} {} V{} H{}" fill="none" stroke="url(#chrome)" stroke-width="4.5" stroke-linecap="square" opacity=".9"/>"#,
                f1(lx),
                f1(ground + 12.0),
                f1(ground),
                f1(size + 8.0)
            );
            for j in 0..3 {
                let j = f64::from(j);
                let _ = write!(
                    back,
                    r##"<path d="M{} {} l-6 0" stroke="#fff" stroke-width="1.6" stroke-linecap="round" opacity="{:.1}"/>"##,
                    f1(2.0 - j * 6.0),
                    f1(ground - 30.0 + j * 5.0),
                    0.8 - j * 0.2
                );
            }
        }
        Family::Tech => {
            let _ = write!(
                back,
                r#"<path d="M-2 {0} H{1} " stroke="url(#chrome)" stroke-width="3.5" opacity=".85"/>"#,
                f1(ground),
                f1(size + 2.0)
            );
            let (rr, rx, ry) = (30.0 + r.next() * 4.0, cx, ground - 30.0);
            let arc = format!(
                "M{} {} A{rr:.1} {rr:.1} 0 1 1 {} {}",
                f1(rx - rr * 0.97),
                f1(ry - rr * 0.26),
                f1(rx + rr * 0.996),
                f1(ry - rr * 0.087)
            );
            let _ = write!(
                back,
                r#"<path d="{arc}" fill="none" stroke="{tc}" stroke-width="7" stroke-linecap="round" opacity=".18"/><path d="{arc}" fill="none" stroke="{tc}" stroke-width="2.4" stroke-linecap="round" opacity=".7"/>"#
            );
        }
        Family::Move => {}
    }
    (back, front)
}

/// The grey placeholder in the 94 box, and its impact point.
fn placeholder(character: &str, mv: &str) -> (String, (f64, f64)) {
    let cx = 47.0;
    let label = esc(&format!("{character} \u{b7} {mv}"));
    (
        format!(
            r##"<g><rect x="{}" y="24" width="84" height="46" rx="23" fill="#70757e" fill-opacity=".92" stroke="#c9ced6" stroke-width="1.1" stroke-dasharray="3 2.4"/><text x="{cx}" y="49.5" text-anchor="middle" {FONT_SANS} font-size="7.4" fill="#f4f5f7">{label}</text></g>"##,
            cx - 42.0
        ),
        (cx + 42.0, 47.0),
    )
}

/// The figure in its 94 box at the origin: the silhouette tinted (or the placeholder), and
/// where its impact point is.
/// The colour of a silhouette's effect paths (`id="fx"`).
const FX_COLOUR: &str = "#e9f6ff";

fn figure(face: &MoveFace, sil: Option<&Silhouette>) -> (String, (f64, f64)) {
    match sil {
        Some(s) => (
            format!(
                r#"<g filter="url(#t)">{}</g>{}"#,
                s.group(94.0),
                // the effect over the figure: light, with the ink rim, so a shine reads inside Fox
                match s.fx_group(94.0) {
                    g if g.is_empty() => g,
                    g => format!(r#"<g filter="url(#fx)">{g}</g>"#),
                }
            ),
            (s.anchor.0 * 94.0, s.anchor.1 * 94.0),
        ),
        None => placeholder(&face.character, &face.mv),
    }
}

/// The sun's spikes: one per value.
fn spikes(vals: &[f32], mx: f64, sun: (f64, f64, f64), r: &mut Rng) -> String {
    let (sunx, suny, sunr) = sun;
    let zero = [0.0];
    let vals = if vals.is_empty() { &zero[..] } else { vals };
    let n = vals.len() as f64;
    let mut s = String::new();
    for (i, v) in vals.iter().enumerate() {
        let ang = (i as f64 / n) * PI * 2.0 + r.next() * 0.3;
        let ln = sunr + 8.0 + (f64::from(*v) / mx) * 26.0;
        let _ = write!(
            s,
            r#"<path d="M{} {} L{} {} L{} {}Z"/>"#,
            f1(sunx),
            f1(suny),
            f1(sunx + (ang - 0.05).cos() * ln),
            f1(suny + (ang - 0.05).sin() * ln),
            f1(sunx + (ang + 0.05).cos() * ln),
            f1(suny + (ang + 0.05).sin() * ln)
        );
    }
    s
}

/// The slatted mask over the sun.
fn sun_mask(x: f64, y: f64, w: f64, h: f64, sun: (f64, f64, f64), slats: u32) -> String {
    let mut s =
        format!(r##"<mask id="m"><rect x="{x}" y="{y}" width="{w}" height="{h}" fill="#fff"/>"##);
    for i in 0..slats {
        let f = f64::from(i + 1) / f64::from(slats + 1);
        let _ = write!(
            s,
            r##"<rect x="{x}" y="{}" width="{w}" height="{}" fill="#000"/>"##,
            f1(sun.1 + sun.2 * f * 0.95),
            f1(1.2 + f * 4.5)
        );
    }
    s.push_str("</mask>");
    s
}

fn max_val(vals: &[f32]) -> f64 {
    vals.iter().copied().fold(1.0_f32, f32::max).into()
}

fn tier_of(face: &MoveFace) -> usize {
    usize::from(face.tier.clamp(1, 5))
}

/// The seed of a face's variation (sun, slats, stars): the player's season with the move, so a
/// move's badge and its cards share their sky.
fn seed(face: &MoveFace) -> u32 {
    fnv1a(&format!(
        "{}-{}-{}|{}",
        face.account, face.season, face.character, face.mv
    ))
}

// ---- the card (cards.py) -----------------------------------------------------------------------

/// The card's frame.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    Tier,
    Shine,
    Dusk,
}

/// The card's SVG (a 300×420 card drawn at 400×560).
pub fn card_svg(
    face: &MoveFace,
    ctx: &FaceCtx,
    kind: &CardKind,
    sil: Option<&Silhouette>,
) -> String {
    let info = info_of(&face.character, &face.mv).unwrap_or(&MOVES[0]);
    let tier = tier_of(face);
    let tc = TIERC[tier];
    let moment = match kind {
        CardKind::Moment(m) => Some(m),
        _ => None,
    };
    let whiff = *kind == CardKind::Whiff;
    let frame = if moment.is_some() {
        Frame::Dusk
    } else if face.shine {
        Frame::Shine
    } else {
        Frame::Tier
    };
    let ink = match frame {
        Frame::Shine => "#ffd27a",
        Frame::Dusk => "#ff9fbf",
        Frame::Tier => tc,
    };
    let mut r = Rng(seed(face));
    r.next();
    r.next();
    r.next();
    let sun = (
        70.0 + r.next() * 60.0,
        98.0 + r.next() * 10.0,
        40.0 + r.next() * 10.0,
    );
    let (sunx, suny, sunr) = sun;
    let slats = 4 + (r.next() * 4.0) as u32;
    let gridn = 8 + (r.next() * 6.0) as u32;
    let vals: &[f32] = if whiff { &face.whiff_vals } else { &face.vals };
    let (wx, wy, ww, wh) = (21.0, 53.0, 258.0, 273.0);

    let lin = |id: &str, stops: &[(f64, &str)], (x1, y1, x2, y2): (f64, f64, f64, f64)| {
        let mut s =
            format!(r#"<linearGradient id="{id}" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}">"#);
        for (o, c) in stops {
            let _ = write!(s, r#"<stop offset="{o}" stop-color="{c}"/>"#);
        }
        s + "</linearGradient>"
    };
    let diag = (0.0, 0.0, 1.0, 1.0);
    let (frame_grad, pane) = match frame {
        Frame::Shine => (
            lin(
                "fr",
                &[
                    (0.0, "#f54171"),
                    (0.36, "#ffd27a"),
                    (0.72, "#9ef0ff"),
                    (1.0, "#ab24b1"),
                ],
                (0.0, 0.0, 1.0, 0.55),
            ),
            lin(
                "pn",
                &[(0.0, "#160b38"), (0.45, "#2b1165"), (1.0, "#6a1a6e")],
                (0.0, 0.0, 0.6, 1.0),
            ),
        ),
        Frame::Dusk => (
            lin(
                "fr",
                &[
                    (0.0, "#f3dbe6"),
                    (0.16, "#f54171"),
                    (0.36, "#2b1165"),
                    (0.52, "#ab24b1"),
                    (0.70, "#1a3a82"),
                    (0.86, "#ffd0e0"),
                    (1.0, "#2b1165"),
                ],
                diag,
            ),
            lin(
                "pn",
                &[
                    (0.0, "#2b1165"),
                    (0.37, "#1a3a82"),
                    (0.69, "#ab24b1"),
                    (1.0, "#f54171"),
                ],
                (0.0, 0.0, 0.0, 1.0),
            ),
        ),
        Frame::Tier => (
            if tier >= 5 {
                lin(
                    "fr",
                    &[
                        (0.0, "#fff3c4"),
                        (0.20, "#4c5562"),
                        (0.40, "#1c2128"),
                        (0.52, "#ffd27a"),
                        (0.64, "#1c2128"),
                        (0.82, "#4c5562"),
                        (1.0, "#fff3c4"),
                    ],
                    diag,
                )
            } else {
                lin(
                    "fr",
                    &[
                        (0.0, "#3a414c"),
                        (0.30, "#1c2128"),
                        (0.52, "#4c5562"),
                        (0.74, "#1c2128"),
                        (1.0, "#3a414c"),
                    ],
                    diag,
                )
            },
            format!(
                r##"<radialGradient id="pn" cx=".5" cy=".32" r=".75"><stop offset="0" stop-color="{}"/><stop offset=".72" stop-color="#070b14"/></radialGradient>"##,
                mix(tc, "#0b1220", 0.30)
            ),
        ),
    };

    let mut o = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 300 420"><defs>"#
    );
    o.push_str(gradient_defs());
    o.push_str(&frame_grad);
    o.push_str(&pane);
    o.push_str(r##"<linearGradient id="in" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#181c22"/><stop offset="1" stop-color="#0d1014"/></linearGradient><linearGradient id="ln" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#fff" stop-opacity=".14"/><stop offset="1" stop-color="#fff" stop-opacity=".04"/></linearGradient><pattern id="ht" width="6" height="6" patternUnits="userSpaceOnUse" patternTransform="rotate(45)"><rect width="1" height="6" fill="#fff" fill-opacity=".035"/></pattern>"##);
    let _ = write!(
        o,
        r#"<clipPath id="w"><rect x="{wx}" y="{wy}" width="{ww}" height="{wh}" rx="3"/></clipPath>"#
    );
    o.push_str(&tint_filter(slot_colour(ctx.costume)));
    o.push_str(&sun_mask(-20.0, -20.0, 240.0, 260.0, sun, slats));
    if frame == Frame::Shine {
        o.push_str(r##"<pattern id="sp" width="37" height="41" patternUnits="userSpaceOnUse"><circle cx="1" cy="1" r="1" fill="#fff" fill-opacity=".9"/><circle cx="12" cy="8" r=".8" fill="#fff0c8" fill-opacity=".8"/><circle cx="25" cy="27" r=".7" fill="#fff" fill-opacity=".7"/></pattern>"##);
    }
    o.push_str("</defs>");

    // the frame and the inner panel
    o.push_str(r##"<rect width="300" height="420" rx="16" fill="url(#fr)"/><rect x=".5" y=".5" width="299" height="419" rx="15.5" fill="none" stroke="#fff" stroke-opacity=".18"/>"##);
    if frame == Frame::Tier {
        let _ = write!(
            o,
            r#"<rect x="1" y="1" width="298" height="418" rx="15" fill="none" stroke="{tc}" stroke-width="2"/>"#
        );
    }
    o.push_str(r#"<rect x="11" y="11" width="278" height="398" rx="8" fill="url(#in)"/><rect x="11" y="11" width="278" height="398" rx="8" fill="url(#ht)"/>"#);

    // the head: the card's name and the tier's numeral (a special frame has its pin instead)
    let name = match kind {
        CardKind::Whiff => info
            .whiff
            .map_or_else(|| format!("{} Whiff", info.card), str::to_owned),
        _ => info.card.to_owned(),
    };
    let numeral = if frame == Frame::Tier { ROM[tier] } else { "" };
    let room = if frame == Frame::Tier { 220.0 } else { 190.0 };
    let len = name.chars().count() as f32;
    let fs = if len <= 16.0 {
        26.0
    } else {
        (26.0 * 16.0 / len).max(17.0)
    };
    let fs = DISP.fit(fs, &name, room);
    let _ = write!(
        o,
        r##"<text x="23" y="42" {FONT_DISPLAY} font-size="{fs:.1}" fill="#e9edf5">{}</text>"##,
        esc(&name.to_uppercase())
    );
    if !numeral.is_empty() {
        let _ = write!(
            o,
            r#"<text transform="translate(277 42) {SLANT}" text-anchor="end" {FONT_DISPLAY} font-size="26" fill="{ink}">{numeral}</text>"#
        );
    }

    // the window: the pane, then the scene in the badge's coordinates
    let _ = write!(
        o,
        r#"<g clip-path="url(#w)"><rect x="{wx}" y="{wy}" width="{ww}" height="{wh}" fill="url(#pn)"/><g transform="translate(21 55.6) scale(1.29)">"#
    );
    if CLEAN {
        // a plain floor: the figure stands on it
        let _ = write!(
            o,
            r#"<path d="M-20 166 H220" stroke="{tc}" stroke-opacity=".55" stroke-width="1"/><rect x="-20" y="166.5" width="240" height="60" fill="{INK}" fill-opacity=".55"/>"#
        );
    } else {
        for _ in 0..16 {
            let (cx, cy, rr, op) = (
                4.0 + r.next() * 192.0,
                8.0 + r.next() * 80.0,
                0.4 + r.next() * 0.9,
                0.3 + r.next() * 0.6,
            );
            let _ = write!(
                o,
                r##"<circle cx="{}" cy="{}" r="{rr:.2}" fill="#fff" opacity="{op:.2}"/>"##,
                f1(cx),
                f1(cy)
            );
        }
        let mx = max_val(vals);
        let _ = write!(
            o,
            r#"<g fill="{tc}" opacity="{}">{}</g>"#,
            if whiff { 0.22 } else { 0.38 },
            spikes(vals, mx, sun, &mut r)
        );
        let _ = write!(
            o,
            r#"<circle cx="{}" cy="{}" r="{}" fill="url(#sun)" mask="url(#m)"/>"#,
            f1(sunx),
            f1(suny),
            f1(sunr)
        );
        let _ = write!(
            o,
            r#"<rect x="-20" y="166" width="240" height="60" fill="{INK}"/><g stroke="rgba(41,224,255,.35)" stroke-width=".8">"#
        );
        for i in 0..=gridn {
            let _ = write!(
                o,
                r#"<path d="M{} 166 L{} 226"/>"#,
                f1(sunx),
                f1(-40.0 + f64::from(i) * (280.0 / f64::from(gridn)))
            );
        }
        o.push_str(r#"<path d="M-20 172 H220 M-20 181 H220 M-20 195 H220"/></g><path d="M-20 166 H220" stroke="rgba(255,46,136,.7)" stroke-width="1"/>"#);
        o.push_str(&stage_svg(ctx.stage, tc, info.family == Family::Ledge));
        // the sparkline: each counted event in game order (whiffs hollow)
        if !vals.is_empty() {
            let step = 160.0 / (vals.len().max(2) - 1) as f64;
            let pts: Vec<(f64, f64)> = vals
                .iter()
                .enumerate()
                .map(|(k, v)| (20.0 + k as f64 * step, 30.0 - (f64::from(*v) / mx) * 20.0))
                .collect();
            let line: Vec<String> = pts
                .iter()
                .map(|(x, y)| format!("{},{}", f1(*x), f1(*y)))
                .collect();
            let _ = write!(
                o,
                r##"<path d="M20 30 H180" stroke="rgba(255,255,255,.18)" stroke-width=".6" stroke-dasharray="2 3"/><polyline points="{}" fill="none" stroke="#fff" stroke-width="1.3" stroke-linejoin="round" opacity=".85"{}/>"##,
                line.join(" "),
                if whiff {
                    r#" stroke-dasharray="3 2""#
                } else {
                    ""
                }
            );
            for (k, (x, y)) in pts.iter().enumerate() {
                let (x, y) = (f1(*x), f1(*y));
                if whiff {
                    let _ = write!(
                        o,
                        r#"<circle cx="{x}" cy="{y}" r="1.7" fill="{INK}" stroke="{tc}" stroke-width=".9"/>"#
                    );
                } else if face.kill_idx.contains(&(k as u32)) {
                    let _ = write!(
                        o,
                        r##"<path transform="translate({x} {y})" d="M0 -5 1.4 -1.4 5 0 1.4 1.4 0 5 -1.4 1.4 -5 0 -1.4 -1.4Z" fill="#ff5a36" stroke="#fff" stroke-width=".5"/>"##
                    );
                } else {
                    let _ = write!(o, r#"<circle cx="{x}" cy="{y}" r="1.6" fill="{tc}"/>"#);
                }
            }
        }
    }
    // the figure: drawn as on the badge (box 94), scaled up as one group
    let fig = 136.0;
    let fcx = if CLEAN { 100.0 } else { 100.0 + (sunx - 100.0) * 0.35 };
    let (bx, by) = if CLEAN && sil.is_some() {
        (fcx - fig / 2.0, 166.0 - fig)
    } else {
        (fcx - fig / 2.0, 160.0 - fig * 960.0 / 1024.0)
    };
    let _ = write!(
        o,
        r#"<g transform="translate({} {}) scale({:.4})">"#,
        f1(bx),
        f1(by),
        fig / 94.0
    );
    let (back, front) = family_props(info.family, &mut r, tc);
    if !CLEAN {
        o.push_str(&back);
    }
    let fit = sil.filter(|_| CLEAN).map(Silhouette::fitted);
    let (fig_svg, anchor) = figure(face, fit.as_ref().or(sil));
    o.push_str(&fig_svg);
    if !CLEAN {
        o.push_str(&front);
    }
    let ang = f64::from(face.angle);
    if CLEAN {
    } else if whiff {
        o.push_str(&miss_streak(anchor.0, anchor.1, ang, tc, 30.0));
    } else {
        let ka = -ang * PI / 180.0;
        o.push_str(&rays(
            anchor.0 + ka.cos() * 7.0,
            anchor.1 + ka.sin() * 7.0,
            ang,
            tc,
            5,
            30.0,
        ));
    }
    o.push_str("</g></g>");
    if frame == Frame::Shine {
        let _ = write!(
            o,
            r#"<rect x="{wx}" y="{wy}" width="{ww}" height="{wh}" fill="url(#sp)" opacity=".55"/>"#
        );
    }
    // the stats over the window's floor
    let unit = info.unit;
    let best = |v: f32| format!("{}{unit}", v.round() as i64);
    let stat = match kind {
        CardKind::Whiff => format!("{} whiffs \u{b7} streak {}", face.whiffs, face.whiff_streak),
        CardKind::Moment(m) => format!(
            "{} at {} \u{b7} {} hits",
            if m.kill { "kill" } else { "hit" },
            best(m.value),
            face.hits
        ),
        CardKind::Hit => {
            let b = if face.hits > 0 && (unit == "%" || unit == "f") {
                format!(" \u{b7} best {}", best(face.best))
            } else {
                String::new()
            };
            format!("{} hits \u{b7} {} kills{b}", face.hits, face.kills)
        }
    };
    let sw = stat.chars().count() as f64 * 6.2 + 14.0;
    let _ = write!(
        o,
        r##"<rect x="{}" y="{}" width="{}" height="17" rx="2" fill="#0a0c0e" fill-opacity=".8" stroke="{ink}" stroke-opacity=".55" stroke-width=".8"/><text x="{}" y="{}" {FONT_MONO} font-size="10" letter-spacing=".4" fill="#e9edf5">{}</text>"##,
        wx + 6.0,
        wy + wh - 24.0,
        f1(sw),
        wx + 13.0,
        wy + wh - 12.0,
        esc(&stat)
    );
    let _ = write!(
        o,
        r#"<text x="{}" y="{}" text-anchor="end" {FONT_MONO} font-size="8" letter-spacing="1" fill="rgba(233,237,245,.7)">{}</text></g>"#,
        wx + ww - 7.0,
        wy + 11.0,
        esc(&engraving_of(face, ctx, moment))
    );
    // the window's edge
    o.push_str(r##"<rect x="20" y="52" width="260" height="275" rx="4" fill="none" stroke="#fff" stroke-opacity=".7" stroke-width="2"/><rect x="18.5" y="50.5" width="263" height="278" rx="5" fill="none" stroke="#000" stroke-opacity=".6" stroke-width="1"/>"##);

    // the line: who and the season
    let who = format!(
        "{} \u{b7} {}",
        ctx.name,
        crate::cards::char_name(ext_id(&face.character))
    );
    let plain = crate::recap::image::PLAIN;
    let season = plain.clip(12.0, &ctx.season_name, 80.0);
    let who = plain.clip(12.0, &who, 232.0 - season.chars().count() as f32 * 7.0);
    let _ = write!(
        o,
        r##"<rect x="21" y="334" width="258" height="21" rx="2" fill="url(#ln)"/><text x="29" y="348.5" {FONT_SANS} font-size="12" fill="#e9edf5">{}</text><text x="271" y="348.5" text-anchor="end" {FONT_SANS} font-size="12" fill="#8a93a6">{}</text>"##,
        esc(&who),
        esc(&season)
    );
    // the foot: the big number and its label, the card's code
    let big = if whiff { face.whiffs } else { face.hits }.to_string();
    let _ = write!(
        o,
        r##"<text transform="translate(23 397) {SLANT}" {FONT_DISPLAY} font-size="46" fill="#e9edf5">{big}</text>"##
    );
    let _ = write!(
        o,
        r##"<text x="{}" y="397" {FONT_MONO} font-size="10" letter-spacing="1.4" fill="#8a93a6">{}</text>"##,
        f1(23.0 + big.len() as f64 * 21.0 + 10.0),
        if whiff { "WHIFFS" } else { "HITS" }
    );
    let code = match kind {
        CardKind::Moment(m) => format!("{}-M{}", info.code, m.id),
        CardKind::Whiff => format!("{}-{}{}W", info.code, face.account, ROM[tier]),
        CardKind::Hit => format!("{}-{}{}", info.code, face.account, ROM[tier]),
    };
    let cx = 277.0 - code.chars().count() as f64 * 6.6;
    let _ = write!(
        o,
        r##"<rect x="{}" y="388" width="7" height="7" fill="{ink}" transform="rotate(45 {} 391.5)"/><text x="277" y="395" text-anchor="end" {FONT_MONO} font-size="11" fill="#8a93a6">{}</text>"##,
        f1(cx - 13.0),
        f1(cx - 9.5),
        esc(&code)
    );
    // the special frames' pin
    let pin = match frame {
        Frame::Shine => Some(("#1", "#ffd27a")),
        Frame::Dusk => Some(("1/1", "#ff9fbf")),
        Frame::Tier => None,
    };
    if let Some((t, pc)) = pin {
        let w = 14.0 + t.len() as f64 * 11.0;
        let _ = write!(
            o,
            r##"<g transform="translate({} 24) rotate(8)"><rect x="{}" y="-15" width="{}" height="29" fill="#0a0c0e" stroke="{pc}" stroke-width="2"/><text x="0" y="8" text-anchor="middle" {FONT_DISPLAY} font-size="22" fill="{pc}">{t}</text></g>"##,
            f1(300.0 - 14.0 - w / 2.0),
            f1(-w / 2.0),
            f1(w)
        );
    }
    o.push_str("</svg>");
    o
}

fn engraving_of(face: &MoveFace, ctx: &FaceCtx, moment: Option<&Moment>) -> String {
    let left = moment.map_or_else(
        || format!("S{}", ctx.season_no),
        |m| format!("F{}", m.frame),
    );
    let hexs = format!("{:x}", seed(face));
    format!("{left} \u{b7} {}", hexs[..hexs.len().min(4)].to_uppercase())
}

/// The external id of a catalog character (0 for an unknown one).
fn ext_id(character: &str) -> i64 {
    CHARACTERS
        .iter()
        .position(|c| *c == character)
        .map_or(0, |i| i as i64)
}

/// The card's face as PNG (400×560).
pub fn render_card(
    face: &MoveFace,
    ctx: &FaceCtx,
    kind: &CardKind,
    sil: Option<&Silhouette>,
) -> Result<Vec<u8>, String> {
    crate::recap::image::render_png(&card_svg(face, ctx, kind, sil))
}

/// The pared-down card art: the figure, its effect and a floor, without the sun, stars,
/// sparkline, stage outline, props and impact rays.
pub const CLEAN: bool = true;
/// How much [`Silhouette::fitted`] may enlarge a pose.
pub const FIT_MAX: f64 = 2.4;

// ---- the badge (render.py) ---------------------------------------------------------------------

/// The hex badge's SVG (256 px).
pub fn badge_svg(face: &MoveFace, ctx: &FaceCtx, sil: Option<&Silhouette>) -> String {
    let info = info_of(&face.character, &face.mv).unwrap_or(&MOVES[0]);
    let tier = tier_of(face);
    let tc = TIERC[tier];
    let mut r = Rng(seed(face));
    let hue = ((r.next() - 0.5) * 64.0).round();
    let (s1, s2) = (0.30 + r.next() * 0.12, 0.62 + r.next() * 0.12);
    let sun = (
        70.0 + r.next() * 60.0,
        98.0 + r.next() * 10.0,
        40.0 + r.next() * 10.0,
    );
    let (sunx, suny, sunr) = sun;
    let slats = 4 + (r.next() * 4.0) as u32;
    let gridn = 8 + (r.next() * 6.0) as u32;
    let hexp = "M100 6 L192 56 L192 164 L100 214 L8 164 L8 56 Z";

    let mut o = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{BADGE_PX}" height="{BADGE_PX}" viewBox="-10 0 220 220"><defs>"#
    );
    o.push_str(gradient_defs());
    let _ = write!(
        o,
        r##"<clipPath id="c"><path d="{hexp}"/></clipPath><linearGradient id="s" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0d0a24"/><stop offset="{s1:.2}" stop-color="#2b1165"/><stop offset="{s2:.2}" stop-color="#1a3a82"/><stop offset=".86" stop-color="#ab24b1"/><stop offset="1" stop-color="#f54171"/></linearGradient><filter id="h"><feColorMatrix type="hueRotate" values="{hue}"/></filter>"##
    );
    o.push_str(&tint_filter(slot_colour(ctx.costume)));
    o.push_str(&sun_mask(0.0, 0.0, 200.0, 220.0, sun, slats));
    o.push_str(r#"</defs><g clip-path="url(#c)"><g filter="url(#h)"><rect width="200" height="220" fill="url(#s)"/>"#);
    for _ in 0..16 {
        let (cx, cy, rr, op) = (
            10.0 + r.next() * 180.0,
            14.0 + r.next() * 70.0,
            0.4 + r.next() * 0.9,
            0.3 + r.next() * 0.6,
        );
        let _ = write!(
            o,
            r##"<circle cx="{}" cy="{}" r="{rr:.2}" fill="#fff" opacity="{op:.2}"/>"##,
            f1(cx),
            f1(cy)
        );
    }
    let vals = &face.vals;
    let mx = max_val(vals);
    let _ = write!(
        o,
        r#"<g fill="{tc}" opacity=".38">{}</g>"#,
        spikes(vals, mx, sun, &mut r)
    );
    let _ = write!(
        o,
        r#"<circle cx="{}" cy="{}" r="{}" fill="url(#sun)" mask="url(#m)"/></g>"#,
        f1(sunx),
        f1(suny),
        f1(sunr)
    );
    // the floor grid toward the sun
    let _ = write!(
        o,
        r#"<rect x="0" y="166" width="200" height="60" fill="{INK}"/><g stroke="rgba(41,224,255,.35)" stroke-width=".8">"#
    );
    for i in 0..=gridn {
        let _ = write!(
            o,
            r#"<path d="M{} 166 L{} 226"/>"#,
            f1(sunx),
            f1(-40.0 + f64::from(i) * (280.0 / f64::from(gridn)))
        );
    }
    o.push_str(r#"<path d="M0 172 H200 M0 181 H200 M0 195 H200"/></g><path d="M0 166 H200" stroke="rgba(255,46,136,.7)" stroke-width="1"/>"#);
    o.push_str(&stage_svg(ctx.stage, tc, info.family == Family::Ledge));
    // the sparkline
    if !vals.is_empty() {
        let step = 144.0 / (vals.len().max(2) - 1) as f64;
        let pts: Vec<(f64, f64)> = vals
            .iter()
            .enumerate()
            .map(|(k, v)| (28.0 + k as f64 * step, 56.0 - (f64::from(*v) / mx) * 32.0))
            .collect();
        let line: Vec<String> = pts
            .iter()
            .map(|(x, y)| format!("{},{}", f1(*x), f1(*y)))
            .collect();
        let _ = write!(
            o,
            r##"<path d="M28 56 H172" stroke="rgba(255,255,255,.18)" stroke-width=".6" stroke-dasharray="2 3"/><polyline points="{}" fill="none" stroke="#fff" stroke-width="1.6" stroke-linejoin="round" opacity=".9"/>"##,
            line.join(" ")
        );
        for (k, (x, y)) in pts.iter().enumerate() {
            let (x, y) = (f1(*x), f1(*y));
            if face.kill_idx.contains(&(k as u32)) {
                let _ = write!(
                    o,
                    r##"<path transform="translate({x} {y})" d="M0 -6 1.6 -1.6 6 0 1.6 1.6 0 6 -1.6 1.6 -6 0 -1.6 -1.6Z" fill="#ff5a36" stroke="#fff" stroke-width=".6"/>"##
                );
            } else {
                let _ = write!(o, r#"<circle cx="{x}" cy="{y}" r="1.9" fill="{tc}"/>"#);
            }
        }
    }
    // the figure
    let fcx = 100.0 + (sunx - 100.0) * 0.35;
    let _ = write!(o, r#"<g transform="translate({} 64)">"#, f1(fcx - 47.0));
    let (back, front) = family_props(info.family, &mut r, tc);
    o.push_str(&back);
    let (fig_svg, anchor) = figure(face, sil);
    o.push_str(&fig_svg);
    o.push_str(&front);
    let ang = f64::from(face.angle);
    let ka = -ang * PI / 180.0;
    o.push_str(&rays(
        anchor.0 + ka.cos() * 7.0,
        anchor.1 + ka.sin() * 7.0,
        ang,
        tc,
        5,
        30.0,
    ));
    o.push_str("</g>");
    // engraved: the season and the seed
    let _ = write!(
        o,
        r#"<text x="100" y="194" text-anchor="middle" font-family="'Hasklig'" font-weight="400" font-size="7.5" letter-spacing="1.2" fill="rgba(233,237,245,.75)">{}</text></g>"#,
        esc(&engraving_of(face, ctx, None))
    );
    if tier >= 5 {
        let _ = write!(
            o,
            r#"<path d="{hexp}" fill="none" stroke="url(#chrome)" stroke-width="5"/><path d="M100 13 L186 60 L186 160 L100 207 L14 160 L14 60 Z" fill="none" stroke="{tc}" stroke-width="1" opacity=".7"/>"#
        );
    } else {
        let _ = write!(
            o,
            r#"<path d="{hexp}" fill="none" stroke="{tc}" stroke-width="3"/>"#
        );
    }
    o.push_str("</svg>");
    o
}

/// The badge as PNG (256 px).
pub fn render_badge(
    face: &MoveFace,
    ctx: &FaceCtx,
    sil: Option<&Silhouette>,
) -> Result<Vec<u8>, String> {
    crate::recap::image::render_png(&badge_svg(face, ctx, sil))
}

// ---- the data ----------------------------------------------------------------------------------

/// `account`'s season with `character`'s `mv` (`moves::for_account`, design part 2).
async fn face_data(
    state: &AppState,
    account: i64,
    season: i64,
    character: &str,
    mv: &str,
) -> Option<MoveFace> {
    // a projectile or tether card (`laser`, `hookshot`) shows the stats of the move that makes it
    let source = projectile_source(character, mv).unwrap_or(mv);
    let mut conn = state.db.acquire().await.ok()?;
    let rows = crate::moves::for_account(&mut conn, account, season).await.ok()?;
    let m = rows.into_iter().find(|m| m.character == character && m.mv == source)?;
    Some(MoveFace {
        account: m.account,
        season: m.season,
        character: m.character,
        mv: mv.to_owned(),
        hits: m.hits,
        whiffs: m.whiffs,
        kills: m.kills,
        vals: m.vals,
        kill_idx: m.kill_idx,
        whiff_vals: m.whiff_vals,
        whiff_streak: m.whiff_streak,
        angle: m.angle,
        best: m.best,
        holds: m.holds,
        share: m.share,
        tier: m.tier,
        shine: m.shine,
    })
}

/// A `card_moments` row with its player's season with the move (design part 5).
/// `None` for no such moment. A season without the move's stats (they are summed again each
/// minute) shows the bare move.
async fn moment_data(state: &AppState, id: i64) -> Option<(MoveFace, Moment)> {
    let mut conn = state.db.acquire().await.ok()?;
    let (account, season, character, mv, moment) = crate::moments::card(&mut conn, id).await.ok()??;
    drop(conn);
    let face = match face_data(state, account, season, &character, &mv).await {
        Some(face) => face,
        None => MoveFace { account, season, character, mv, ..MoveFace::default() },
    };
    Some((face, moment))
}

/// The player's name, the costume and stage they played `character` in most that season, the
/// season's name and number. `None` for an unknown season or an anonymised account.
pub async fn face_ctx(
    conn: &mut SqliteConnection,
    account: i64,
    season: i64,
    character: &str,
) -> Result<Option<FaceCtx>, sqlx::Error> {
    let Some(season_name): Option<String> =
        sqlx::query_scalar("SELECT name FROM ladder_seasons WHERE id = ?")
            .bind(season)
            .fetch_optional(&mut *conn)
            .await?
    else {
        return Ok(None);
    };
    if crate::anonymise::is_anonymised(conn, account).await? {
        return Ok(None);
    }
    let season_no: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_seasons WHERE id <= ?")
        .bind(season)
        .fetch_one(&mut *conn)
        .await?;
    let ext = ext_id(character);
    let costume: Option<i64> = sqlx::query_scalar(
        "SELECT v FROM (
           SELECT CASE WHEN s.a = ?1 THEN g.costume_a ELSE g.costume_b END AS v
           FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id
           WHERE s.season_id = ?2 AND g.state = 'counted'
             AND ((s.a = ?1 AND g.char_a = ?3) OR (s.b = ?1 AND g.char_b = ?3))
         ) WHERE v IS NOT NULL GROUP BY v ORDER BY COUNT(*) DESC, v LIMIT 1",
    )
    .bind(account)
    .bind(season)
    .bind(ext)
    .fetch_optional(&mut *conn)
    .await?;
    let stage: Option<i64> = sqlx::query_scalar(
        "SELECT g.stage FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id
         WHERE s.season_id = ?2 AND g.state = 'counted'
           AND ((s.a = ?1 AND g.char_a = ?3) OR (s.b = ?1 AND g.char_b = ?3))
         GROUP BY g.stage ORDER BY COUNT(*) DESC, g.stage LIMIT 1",
    )
    .bind(account)
    .bind(season)
    .bind(ext)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(Some(FaceCtx {
        variant: Variant::Full,
        name: crate::ladder::display_name(conn, account).await?,
        costume: costume.unwrap_or(0),
        stage: stage.unwrap_or(32),
        season_name,
        season_no,
    }))
}

/// The art pack's silhouette files for a face, in the order they are tried: the whiff file (whiff
/// cards), the variant's file, the plain file; each the character's, then `any`'s.
fn silhouette_files(character: &str, mv: &str, whiff: bool, variant: Variant) -> Vec<String> {
    let mut v = Vec::new();
    if whiff {
        v.push(format!("badges/{character}/{mv}-whiff.svg"));
        v.push(format!("badges/any/{mv}-whiff.svg"));
    }
    if variant != Variant::Full {
        let s = variant.suffix();
        v.push(format!("badges/{character}/{mv}{s}.svg"));
        v.push(format!("badges/any/{mv}{s}.svg"));
    }
    v.push(format!("badges/{character}/{mv}.svg"));
    v.push(format!("badges/any/{mv}.svg"));
    v
}

/// The first of `files` the pack has (at most 2 MiB), read off the async workers.
async fn read_first(art: &crate::art::ArtConfig, files: Vec<String>) -> Option<String> {
    let root = art.root();
    tokio::task::spawn_blocking(move || {
        files.iter().find_map(|f| {
            let p = root.join(f);
            let meta = std::fs::metadata(&p).ok()?;
            if !meta.is_file() || meta.len() > 2 << 20 {
                return None;
            }
            std::fs::read_to_string(&p).ok()
        })
    })
    .await
    .ok()
    .flatten()
}

/// What a face shows, as its ETag.
fn digest(what: &str, face: &MoveFace, ctx: &FaceCtx, sil: Option<&str>, pack: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("mv1|{what}|{face:?}|{ctx:?}|{pack}|").as_bytes());
    h.update(sil.unwrap_or("-").as_bytes());
    hex::encode(&h.finalize()[..10])
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Hit,
    Whiff,
    Badge,
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such card")
}

/// `?variant=full|bare|fx` on a face's address.
#[derive(serde::Deserialize, Default)]
pub struct VariantQuery {
    #[serde(default)]
    variant: Variant,
}

#[allow(clippy::too_many_arguments)]
async fn answer(
    state: AppState,
    headers: HeaderMap,
    account: i64,
    season: i64,
    character: String,
    file: String,
    variant: Variant,
    which: Which,
) -> Result<Response, ApiError> {
    state.cfg.ladder.as_ref().ok_or_else(not_found)?;
    let art = state.cfg.art.clone().ok_or_else(not_found)?;
    let pack = crate::art::version(&art).ok_or_else(not_found)?;
    let mv = file
        .strip_suffix(".png")
        .filter(|mv| can_earn(&character, mv))
        .ok_or_else(not_found)?
        .to_owned();
    let face = face_data(&state, account, season, &character, &mv)
        .await
        .ok_or_else(not_found)?;
    let shown = match which {
        Which::Whiff => face.whiffs > 0,
        Which::Hit | Which::Badge => face.holds,
    };
    if !shown {
        return Err(not_found());
    }
    let mut conn = state.db.acquire().await?;
    let ctx = FaceCtx {
        variant,
        ..face_ctx(&mut conn, account, season, &character)
            .await?
            .ok_or_else(not_found)?
    };
    drop(conn);
    let sil = read_first(
        &art,
        silhouette_files(&character, &mv, which == Which::Whiff, variant),
    )
    .await;
    let what = match which {
        Which::Hit => "hit",
        Which::Whiff => "whiff",
        Which::Badge => "badge",
    };
    let tag = digest(what, &face, &ctx, sil.as_deref(), &pack);
    crate::cards::serve_png(&headers, &tag, move || {
        let s = sil.as_deref().and_then(Silhouette::parse);
        match which {
            Which::Hit => render_card(&face, &ctx, &CardKind::Hit, s.as_ref()),
            Which::Whiff => render_card(&face, &ctx, &CardKind::Whiff, s.as_ref()),
            Which::Badge => render_badge(&face, &ctx, s.as_ref()),
        }
    })
    .await
}

type FacePath = Path<(i64, i64, String, String)>;

/// `GET /cards/move/{account}/{season}/{character}/{move}.png`: the hit card of a held move
/// (`{move}` may be one of the character's projectiles; `?variant=bare|fx` picks the silhouette).
/// 404 without a ladder or an art pack, for a move the player does not hold, or an anonymised
/// account. A missing silhouette is the grey placeholder, never a 404.
pub async fn move_card(
    State(state): State<AppState>,
    Path((account, season, character, file)): FacePath,
    Query(q): Query<VariantQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    answer(
        state,
        headers,
        account,
        season,
        character,
        file,
        q.variant,
        Which::Hit,
    )
    .await
}

/// `GET /cards/whiff/{account}/{season}/{character}/{move}.png`: the whiff card (404 without
/// whiffs).
pub async fn whiff_card(
    State(state): State<AppState>,
    Path((account, season, character, file)): FacePath,
    Query(q): Query<VariantQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    answer(
        state,
        headers,
        account,
        season,
        character,
        file,
        q.variant,
        Which::Whiff,
    )
    .await
}

/// `GET /badges/{account}/{season}/{character}/{move}.png`: the hex badge of a held move.
pub async fn badge(
    State(state): State<AppState>,
    Path((account, season, character, file)): FacePath,
    Query(q): Query<VariantQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    answer(
        state,
        headers,
        account,
        season,
        character,
        file,
        q.variant,
        Which::Badge,
    )
    .await
}

/// `GET /cards/moment/{id}.png`: a moment's 1-of-1 card on the dusk frame, its figure from
/// `moments/<id>.svg` (else the move's silhouette, else the placeholder).
pub async fn moment_card(
    State(state): State<AppState>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    state.cfg.ladder.as_ref().ok_or_else(not_found)?;
    let art = state.cfg.art.clone().ok_or_else(not_found)?;
    let pack = crate::art::version(&art).ok_or_else(not_found)?;
    let id: i64 = file
        .strip_suffix(".png")
        .filter(|n| !n.is_empty() && n.len() <= 12 && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse().ok())
        .ok_or_else(not_found)?;
    let (face, moment) = moment_data(&state, id).await.ok_or_else(not_found)?;
    let mut conn = state.db.acquire().await?;
    let ctx = face_ctx(&mut conn, face.account, face.season, &face.character)
        .await?
        .ok_or_else(not_found)?;
    drop(conn);
    let mut files = vec![format!("moments/{id}.svg")];
    files.extend(silhouette_files(
        &face.character,
        &face.mv,
        false,
        Variant::Full,
    ));
    let sil = read_first(&art, files).await;
    let tag = digest(
        &format!("moment|{moment:?}"),
        &face,
        &ctx,
        sil.as_deref(),
        &pack,
    );
    crate::cards::serve_png(&headers, &tag, move || {
        let s = sil.as_deref().and_then(Silhouette::parse);
        render_card(&face, &ctx, &CardKind::Moment(moment), s.as_ref())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic silhouette (a plain polygon, not character art) with its impact point.
    const SIL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><path fill="#000" fill-rule="evenodd" d="M300 960 L380 560 L300 380 L470 220 L560 300 L780 420 L800 470 L600 520 L620 960 L540 960 L500 640 L420 960 Z"/><circle id="impact" cx="790" cy="440" r="12"/></svg>"##;

    fn face() -> MoveFace {
        MoveFace {
            account: 7,
            season: 2,
            character: "falcon".into(),
            mv: "knee".into(),
            hits: 9,
            whiffs: 4,
            kills: 2,
            vals: vec![34.0, 52.0, 61.0, 47.0, 88.0, 73.0, 95.0, 112.0, 58.0],
            kill_idx: vec![6, 7],
            whiff_vals: vec![41.0, 66.0, 30.0, 72.0],
            whiff_streak: 3,
            angle: 38.0,
            best: 112.0,
            holds: true,
            share: 4.8,
            tier: 3,
            shine: false,
        }
    }

    fn ctx() -> FaceCtx {
        FaceCtx {
            variant: Variant::Full,
            name: "Player A".into(),
            costume: 4,
            stage: 31,
            season_name: "Season 2".into(),
            season_no: 2,
        }
    }

    fn decode(png: &[u8]) -> tiny_skia::Pixmap {
        tiny_skia::Pixmap::decode_png(png).expect("a PNG")
    }

    fn sha(b: &[u8]) -> String {
        hex::encode(Sha256::digest(b))
    }

    /// Writes `png` as `<MOVECARDS_PREVIEW>/<name>.png` when that variable is set (to look at the
    /// faces next to the pipeline's).
    fn preview(name: &str, png: &[u8]) {
        if let Some(dir) = std::env::var_os("MOVECARDS_PREVIEW") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
        }
    }

    /// Local look only: MOVECARDS_GALLERY="<dir>|char/file/move/tier,..." draws each hit card with
    /// `<dir>/<char>/<file>.svg` into MOVECARDS_PREVIEW as `<char>-<file>.png`.
    #[test]
    #[ignore]
    fn gallery() {
        let Ok(spec) = std::env::var("MOVECARDS_GALLERY") else { return };
        let out = std::env::var("MOVECARDS_PREVIEW").unwrap_or_default();
        let (dir, list) = spec.split_once('|').unwrap();
        let items: Vec<&str> = list.split(',').collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for _ in 0..16 {
                sc.spawn(|| loop {
                    let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(item) = items.get(k) else { break };
                    let parts: Vec<&str> = item.split('/').collect();
                    let (ch, file, mv) = (parts[0], parts[1], parts[2]);
                    let Ok(tier) = parts[3].parse() else { continue };
                    if !is_move(mv) || std::path::Path::new(&format!("{out}/{ch}-{file}.png")).exists() {
                        continue;
                    }
                    let Ok(svg) = std::fs::read_to_string(format!("{dir}/{ch}/{file}.svg")) else { continue };
                    let Some(sil) = Silhouette::parse(&svg) else { continue };
                    let mut f = face();
                    f.character = ch.into();
                    f.mv = mv.into();
                    f.tier = tier;
                    f.shine = tier >= 4;
                    let Ok(png) = render_card(&f, &ctx(), &CardKind::Hit, Some(&sil)) else { continue };
                    preview(&format!("{ch}-{file}"), &png);
                });
            }
        });
    }

    #[test]
    fn an_effect_path_is_kept_apart_and_drawn_over_the_figure() {
        let svg = SIL.replace("<circle", r##"<path id="fx" fill="#000" d="M500 500 L600 500 L550 600 Z"/><circle"##);
        let s = Silhouette::parse(&svg).expect("usable");
        assert_eq!((s.paths.len(), s.fx.len()), (1, 1));
        assert!(s.fx_group(94.0).contains("M500 500"));
        assert!(!s.group(94.0).contains("M500 500"), "the effect is not part of the tinted figure");
        assert!(Silhouette::parse(SIL).unwrap().fx_group(94.0).is_empty());
    }

    #[test]
    fn the_silhouette_is_read_with_its_impact_point() {
        let s = Silhouette::parse(SIL).expect("usable");
        assert_eq!(s.paths.len(), 1);
        assert_eq!(s.paths[0].1.as_deref(), Some("evenodd"));
        assert!(
            (s.anchor.0 - 790.0 / 1024.0).abs() < 1e-9
                && (s.anchor.1 - 440.0 / 1024.0).abs() < 1e-9
        );
        // without an impact point: the front-top of the shape
        let s = Silhouette::parse(&SIL.replace(r#"id="impact""#, r#"id="x""#)).expect("usable");
        assert!((s.anchor.0 - 800.0 / 1024.0).abs() < 0.01, "{:?}", s.anchor);
        // a half-size canvas is fitted into the square
        let half = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512"><path d="M0 0H10V10Z"/><circle id="impact" cx="256" cy="128" r="4"/></svg>"#;
        assert_eq!(Silhouette::parse(half).unwrap().anchor, (0.5, 0.25));
        // nothing to draw, or a path that is not plain path data: the placeholder
        assert!(Silhouette::parse("<svg></svg>").is_none());
        assert!(Silhouette::parse(r#"<svg><path d="M0 0&quot;/><script>"/></svg>"#).is_none());
        assert!(Silhouette::parse("not svg").is_none());
    }

    #[test]
    fn the_catalog_knows_who_earns_what() {
        assert!(
            can_earn("falcon", "knee") && !can_earn("fox", "knee") && !can_earn("falcon", "fair")
        );
        assert!(
            can_earn("fox", "shine") && can_earn("falco", "shine") && !can_earn("fox", "down_b")
        );
        assert!(
            can_earn("marth", "down_b")
                && can_earn("ganon", "ledgedash")
                && can_earn("pichu", "tech")
        );
        assert!(!can_earn("any", "jab") && !can_earn("fox", "idle") && !can_earn("fox", "../x"));
        assert!(
            can_earn("samus", "missile")
                && can_earn("younglink", "bomb")
                && !can_earn("fox", "missile")
        );
        assert_eq!(projectile_source("ness", "pk_thunder"), Some("up_b"));
        assert!(
            can_earn("link", "hookshot")
                && can_earn("samus", "grapple_beam")
                && can_earn("younglink", "zair")
        );
        assert!(!can_earn("fox", "zair") && !can_earn("samus", "hookshot"));
        assert_eq!(projectile_source("samus", "grapple_beam"), Some("grab"));
        assert_eq!(
            info_of("drmario", "pill").map(|i| i.card),
            Some("Megavitamin")
        );
        assert!(is_move("laser") && is_move("jab") && !is_move("laser-bare"));
        assert_eq!(CHARACTERS[2], "fox");
        assert_eq!(slot_colour(4), "#4f8dff");
        assert_eq!(slot_colour(9), "#a9b4c8");
    }

    #[test]
    fn each_card_is_drawn_the_same_every_time() {
        // MOVECARDS_PREVIEW_SIL=<file.svg>: draw the previews with a real silhouette
        let alt = std::env::var("MOVECARDS_PREVIEW_SIL").ok().and_then(|p| std::fs::read_to_string(p).ok());
        let sil = Silhouette::parse(alt.as_deref().unwrap_or(SIL)).unwrap();
        let mut shine = face();
        shine.shine = true;
        let mut fox = face();
        fox.character = "fox".into();
        fox.mv = "shine".into();
        fox.tier = 5;
        let mut generic = face();
        generic.mv = "dash_attack".into();
        generic.tier = 1;
        let moment = CardKind::Moment(Moment {
            id: 41,
            frame: 7388,
            value: 120.0,
            kill: true,
        });
        let cases: [(&str, &MoveFace, CardKind, Option<&Silhouette>); 6] = [
            ("hit", &face(), CardKind::Hit, Some(&sil)),
            ("hit-shine", &shine, CardKind::Hit, Some(&sil)),
            ("hit-placeholder-tier5", &fox, CardKind::Hit, None),
            ("whiff", &face(), CardKind::Whiff, Some(&sil)),
            ("moment", &face(), moment, Some(&sil)),
            ("hit-generic", &generic, CardKind::Hit, None),
        ];
        let mut seen = Vec::new();
        for (name, f, kind, s) in cases {
            let png = render_card(f, &ctx(), &kind, s).unwrap();
            let p = decode(&png);
            assert_eq!((p.width(), p.height()), (W, H), "{name}");
            assert_eq!(
                sha(&png),
                sha(&render_card(f, &ctx(), &kind, s).unwrap()),
                "{name} is deterministic"
            );
            assert!(!seen.contains(&sha(&png)), "{name} differs from the others");
            seen.push(sha(&png));
            preview(&format!("card-{name}"), &png);
        }
    }

    #[test]
    fn the_badge_is_drawn_the_same_every_time() {
        let sil = Silhouette::parse(SIL).unwrap();
        let png = render_badge(&face(), &ctx(), Some(&sil)).unwrap();
        let p = decode(&png);
        assert_eq!((p.width(), p.height()), (BADGE_PX, BADGE_PX));
        assert_eq!(
            sha(&png),
            sha(&render_badge(&face(), &ctx(), Some(&sil)).unwrap())
        );
        // the corners are outside the hex
        assert_eq!(p.pixel(0, 0).unwrap().alpha(), 0);
        // the figure is tinted with the costume's colour (blue, slot 4) somewhere
        let blue = (0..p.height())
            .flat_map(|y| (0..p.width()).map(move |x| (x, y)))
            .any(|(x, y)| {
                let c = p.pixel(x, y).unwrap().demultiply();
                (c.red(), c.green(), c.blue()) == (0x4f, 0x8d, 0xff)
            });
        assert!(blue, "the silhouette is filled with the slot colour");
        preview("badge", &png);
        let mut v = face();
        v.tier = 5;
        v.mv = "ledgedash".into();
        let png = render_badge(
            &v,
            &FaceCtx {
                costume: 5,
                ..ctx()
            },
            None,
        )
        .unwrap();
        assert_eq!(decode(&png).width(), BADGE_PX);
        preview("badge-placeholder-tier5", &png);
    }

    #[test]
    fn variants_fall_back_to_the_plain_file() {
        assert_eq!(
            silhouette_files("fox", "shine", false, Variant::Full),
            ["badges/fox/shine.svg", "badges/any/shine.svg"]
        );
        assert_eq!(
            silhouette_files("fox", "shine", false, Variant::Fx),
            [
                "badges/fox/shine-fx.svg",
                "badges/any/shine-fx.svg",
                "badges/fox/shine.svg",
                "badges/any/shine.svg"
            ]
        );
        assert_eq!(
            silhouette_files("fox", "shine", true, Variant::Bare)[..3],
            [
                "badges/fox/shine-whiff.svg",
                "badges/any/shine-whiff.svg",
                "badges/fox/shine-bare.svg"
            ]
        );
    }

    #[test]
    fn the_digest_changes_with_what_the_face_shows() {
        let (f, c) = (face(), ctx());
        let a = digest("hit", &f, &c, Some(SIL), "v1");
        assert_eq!(a, digest("hit", &f, &c, Some(SIL), "v1"));
        assert_ne!(a, digest("whiff", &f, &c, Some(SIL), "v1"));
        assert_ne!(a, digest("hit", &f, &c, None, "v1"));
        assert_ne!(a, digest("hit", &f, &c, Some(SIL), "v2"));
        let mut g = face();
        g.hits += 1;
        assert_ne!(a, digest("hit", &g, &c, Some(SIL), "v1"));
    }
}
