//! Trading cards as pictures: one face per ladder player and season, drawn on the server like
//! the site's HTML card (`site.js` `tradingCard`): the frame's metal from the rank (gold 1-3,
//! silver 4-10, copper below), the name and rank, the main's portrait and stock icon from the art
//! pack, the character and the season, the rating and the card number, and the best event
//! finish as a medal. The holographic foil is not in the picture: it is a flag beside it (the
//! pack opener draws it). Card packs (`crate::packs`) carry these faces.
//!
//! The picture is the frame and the type in SVG (rasterised with resvg and the site's own
//! fonts), with the art pack's PNGs composited over it with tiny-skia. Text is labels and
//! numbers only.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;

use crate::db::now_unix;
use crate::ladder::{board, finish, LadderConfig};
use crate::recap::image::{esc, Font, DISP, LABEL, MONO, PLAIN};
use crate::routes::ApiError;
use crate::state::AppState;

/// The picture's size: the pack opener's card cell (400×560).
pub const W: u32 = 400;
pub const H: u32 = 560;

/// The frame's metal: the season rank's tier (`site.js` `TIERS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    Gold,
    Silver,
    Copper,
}

impl Frame {
    /// Gold for ranks 1-3, silver for 4-10, copper below them and for an unranked player.
    pub fn of(rank: Option<usize>) -> Self {
        match rank {
            Some(1..=3) => Frame::Gold,
            Some(4..=10) => Frame::Silver,
            _ => Frame::Copper,
        }
    }
}

/// A card's rarity in a pack: copper is common, silver rare, gold ultra, and a foil card
/// (`finish::achievement`) secret whatever its frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Rarity {
    Common,
    Rare,
    Ultra,
    Secret,
}

impl Rarity {
    pub fn of(frame: Frame, foil: bool) -> Self {
        match (foil, frame) {
            (true, _) => Rarity::Secret,
            (false, Frame::Gold) => Rarity::Ultra,
            (false, Frame::Silver) => Rarity::Rare,
            (false, Frame::Copper) => Rarity::Common,
        }
    }
}

/// Everything a card shows: a player's card of one season.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub account: i64,
    pub season: i64,
    pub name: String,
    /// The rank on the board: when the season ended, else now. `None`: not on the board.
    pub rank: Option<usize>,
    pub rating: f64,
    /// `(external character, costume)`, once any game counted that season.
    pub main: Option<(i64, i64)>,
    /// The best event finish that season (top 3).
    pub medal: Option<finish::Finish>,
    pub season_name: String,
    /// The season's number (1 for the first).
    pub season_no: i64,
    pub foil: bool,
}

impl Card {
    pub fn frame(&self) -> Frame {
        Frame::of(self.rank)
    }

    pub fn rarity(&self) -> Rarity {
        Rarity::of(self.frame(), self.foil)
    }

    /// The face's address.
    pub fn face_url(&self) -> String {
        format!("/cards/{}/{}.png", self.account, self.season)
    }

    /// A digest of everything the picture shows (with the art pack's version): the ETag.
    fn digest(&self, pack: &str) -> String {
        let mut h = Sha256::new();
        let medal = self.medal.as_ref().map(|m| (m.place, m.event_id));
        h.update(
            format!(
                "v1|{}|{}|{}|{:?}|{}|{:?}|{:?}|{}|{}|{pack}",
                self.account,
                self.season,
                self.name,
                self.rank,
                self.rating.round(),
                self.main,
                medal,
                self.season_name,
                self.season_no
            )
            .as_bytes(),
        );
        hex::encode(&h.finalize()[..10])
    }
}

/// One season's cards, with what every card of it shares read once (the medals, the champion,
/// the mains): build one per season, then ask it for as many cards as needed.
pub struct Deck {
    pub season: i64,
    season_name: String,
    season_no: i64,
    /// When ranks and ratings are read: the season's end, else now.
    at: i64,
    finishes: HashMap<i64, finish::Finish>,
    champion: Option<i64>,
    mains: HashMap<(i64, i64), (i64, i64)>,
}

impl Deck {
    /// `season`'s deck, or `None` for an unknown season.
    pub async fn open(
        db: &sqlx::SqlitePool,
        conn: &mut SqliteConnection,
        cfg: &LadderConfig,
        season: i64,
    ) -> Result<Option<Deck>, ApiError> {
        let row: Option<(String, Option<i64>)> =
            sqlx::query_as("SELECT name, ended_at FROM ladder_seasons WHERE id = ?")
                .bind(season)
                .fetch_optional(&mut *conn)
                .await?;
        let Some((season_name, ended)) = row else { return Ok(None) };
        let season_no: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_seasons WHERE id <= ?")
            .bind(season)
            .fetch_one(&mut *conn)
            .await?;
        Ok(Some(Deck {
            season,
            season_name,
            season_no,
            at: ended.unwrap_or_else(now_unix),
            finishes: finish::season_finishes(db, conn, season).await?,
            champion: finish::champion_before(conn, cfg, season).await?,
            mains: crate::ladder::mains(conn, crate::ladder::MainsOf::Season(season)).await?,
        }))
    }

    /// `account`'s card, or `None` when they have no rating this season (no card) or the
    /// account is anonymised.
    pub async fn card(
        &self,
        conn: &mut SqliteConnection,
        cfg: &LadderConfig,
        account: i64,
    ) -> Result<Option<Card>, ApiError> {
        let rated: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM ladder_ratings WHERE account_id = ? AND season_id = ?")
                .bind(account)
                .bind(self.season)
                .fetch_optional(&mut *conn)
                .await?;
        if rated.is_none() || crate::anonymise::is_anonymised(conn, account).await? {
            return Ok(None);
        }
        let c = crate::ladder::rating::current(conn, cfg, account, self.season, self.at).await?;
        let rank = board::rank(conn, cfg, self.season, self.at, account).await?;
        let medal = self.finishes.get(&account).cloned();
        Ok(Some(Card {
            account,
            season: self.season,
            name: crate::ladder::display_name(conn, account).await?,
            rank,
            rating: c.rating.rating,
            main: self.mains.get(&(0, account)).copied(),
            foil: finish::achievement(medal.as_ref(), self.champion == Some(account)),
            medal,
            season_name: self.season_name.clone(),
            season_no: self.season_no,
        }))
    }
}

/// `account`'s card of `season` ([`Deck::card`]); `None` too for an unknown season.
pub async fn card(
    db: &sqlx::SqlitePool,
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    account: i64,
    season: i64,
) -> Result<Option<Card>, ApiError> {
    match Deck::open(db, conn, cfg, season).await? {
        Some(deck) => deck.card(conn, cfg, account).await,
        None => Ok(None),
    }
}

// ---- the picture ---------------------------------------------------------------------------

/// The characters' names by external id (`site.js` `CHARS`).
const CHARS: [&str; 26] = [
    "Captain Falcon", "Donkey Kong", "Fox", "Mr. Game & Watch", "Kirby", "Bowser", "Link", "Luigi",
    "Mario", "Marth", "Mewtwo", "Ness", "Peach", "Pikachu", "Ice Climbers", "Jigglypuff", "Samus",
    "Yoshi", "Zelda", "Sheik", "Falco", "Young Link", "Dr. Mario", "Roy", "Pichu", "Ganondorf",
];

pub(crate) fn char_name(id: i64) -> String {
    usize::try_from(id).ok().and_then(|i| CHARS.get(i)).map_or_else(|| format!("Character {id}"), |s| (*s).to_owned())
}

/// One metal: the frame's gradient stops (`site.css` `.tc-<metal>`), the window's pane, the ink.
struct Metal {
    frame: [&'static str; 7],
    pane: [&'static str; 3],
    ink: &'static str,
}

fn metal(f: Frame) -> Metal {
    match f {
        Frame::Gold => Metal {
            frame: ["#fff3c4", "#e0a92e", "#7a4f0a", "#ffe08a", "#b8820f", "#fff6d0", "#8a5c0c"],
            pane: ["#ffd36e", "#a8700c", "#2e1d04"],
            ink: "#ffd879",
        },
        Frame::Silver => Metal {
            frame: ["#f4f6fa", "#9aa3b1", "#4a515c", "#e9edf5", "#727b88", "#ffffff", "#59606b"],
            pane: ["#a9b6cb", "#4d5869", "#161b22"],
            ink: "#dfe7f5",
        },
        Frame::Copper => Metal {
            frame: ["#f6d9c4", "#c8693c", "#6e2c12", "#f0a77c", "#9c4521", "#ffdcc4", "#74321a"],
            pane: ["#e08452", "#8c3b1b", "#2c1208"],
            ink: "#ffb98f",
        },
    }
}

/// The medal's enamel by place (`site.css` `.tc-m-*`): rim light, rim dark, highlight, enamel,
/// deep, ink.
fn medal_colors(place: u32) -> Option<[&'static str; 6]> {
    match place {
        1 => Some(["#fff0b0", "#a8730c", "#ffe58a", "#e2a31c", "#8a5806", "#3a2400"]),
        2 => Some(["#ffffff", "#7c8593", "#f2f5fa", "#b8c2d0", "#6c7684", "#1c222b"]),
        3 => Some(["#f0c48c", "#6e3f12", "#e0a45e", "#a9682a", "#5a3210", "#fff1dc"]),
        _ => None,
    }
}

fn ordinal_suffix(n: u32) -> &'static str {
    match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    }
}

/// The card's scale: the HTML card is 300 px wide.
const U: f32 = W as f32 / 300.0;
/// The frame's border, the window's box and the bands.
const PAD: f32 = 11.0 * U;
const HEAD_H: f32 = 42.0 * U;
const LINE_H: f32 = 22.0 * U;
const FOOT_H: f32 = 52.0 * U;

/// The window (portrait) box: x, y, w, h.
fn window() -> (f32, f32, f32, f32) {
    let x = PAD + 10.0 * U;
    let y = PAD + HEAD_H;
    let w = W as f32 - 2.0 * x;
    let h = H as f32 - y - PAD - FOOT_H - LINE_H - 8.0 * U;
    (x, y, w, h)
}

/// The stock icon's box on the line: x, y, size.
fn stock_box() -> (f32, f32, f32) {
    let (_, wy, _, wh) = window();
    let y = wy + wh + 8.0 * U;
    (PAD + 10.0 * U + 8.0, y + (LINE_H - 16.0 * U) / 2.0, 16.0 * U)
}

/// The SVG under the art: frame, panel, window pane, the head, the line and the foot.
/// `art`: whether the portrait will be drawn (else the character's name stands in as type).
fn base_svg(c: &Card, art: bool, stock: bool) -> String {
    let m = metal(c.frame());
    let (w, h) = (W as f32, H as f32);
    let mut s = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}"><defs>"#);
    // 140deg in CSS: towards the bottom right, a little down.
    let _ = write!(s, r#"<linearGradient id="fr" x1="0.18" y1="0" x2="0.82" y2="1">"#);
    for (i, stop) in m.frame.iter().enumerate() {
        let off = [0.0, 0.16, 0.36, 0.52, 0.70, 0.86, 1.0][i];
        let _ = write!(s, r#"<stop offset="{off}" stop-color="{stop}"/>"#);
    }
    s.push_str("</linearGradient>");
    let _ = write!(
        s,
        r##"<linearGradient id="pn" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#181c22"/><stop offset="1" stop-color="#0d1014"/></linearGradient><radialGradient id="pa" cx="0.5" cy="0.32" r="0.75"><stop offset="0" stop-color="{}"/><stop offset="0.55" stop-color="{}"/><stop offset="1" stop-color="{}"/></radialGradient><linearGradient id="ln" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#fff" stop-opacity="0.14"/><stop offset="1" stop-color="#fff" stop-opacity="0.04"/></linearGradient><linearGradient id="ty" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity="0.9"/><stop offset="0.9" stop-color="#fff" stop-opacity="0.15"/></linearGradient><pattern id="hatch" width="6" height="6" patternUnits="userSpaceOnUse" patternTransform="rotate(45)"><rect width="1" height="6" fill="#fff" fill-opacity="0.035"/></pattern></defs>"##,
        m.pane[0], m.pane[1], m.pane[2]
    );
    let r = 16.0 * U;
    let _ = write!(s, r#"<rect width="{w}" height="{h}" rx="{r}" fill="url(#fr)"/>"#);
    let _ = write!(s, r##"<rect x="0.5" y="0.5" width="{}" height="{}" rx="{r}" fill="none" stroke="#fff" stroke-opacity="0.18"/>"##, w - 1.0, h - 1.0);
    let (iw, ih, ir) = (w - 2.0 * PAD, h - 2.0 * PAD, 8.0 * U);
    let _ = write!(s, r#"<rect x="{PAD}" y="{PAD}" width="{iw}" height="{ih}" rx="{ir}" fill="url(#pn)"/>"#);
    let _ = write!(s, r#"<rect x="{PAD}" y="{PAD}" width="{iw}" height="{ih}" rx="{ir}" fill="url(#hatch)"/>"#);

    // The head: the name (left), the rank (right, in the metal's ink); room for the medal.
    let rank = c.rank.map_or_else(|| "\u{2013}".to_owned(), |r| format!("#{r}"));
    let size = 26.0 * U;
    let base = PAD + 9.0 * U + size * 0.82;
    let right_edge = w - PAD - 12.0 * U - if c.medal.as_ref().is_some_and(|m| m.place <= finish::MEDAL_PLACES) { 46.0 * U } else { 0.0 };
    let italic = Font { family: crate::recap::image::DISPLAY, weight: 700, spacing: 0.0, upper: true };
    let _ = write!(
        s,
        r#"<text x="{right_edge}" y="{base}" text-anchor="end" font-style="italic" fill="{}" {}>{}</text>"#,
        m.ink,
        italic.attrs(size),
        esc(&rank)
    );
    let name_max = right_edge - (PAD + 12.0 * U) - (rank.chars().count() as f32 * size * 0.5) - 10.0;
    let name = DISP.clip(size, &c.name, name_max.max(40.0));
    let _ = write!(s, r##"<text x="{}" y="{base}" fill="#e9edf5" {}>{}</text>"##, PAD + 12.0 * U, DISP.attrs(size), esc(&DISP.text(&name)));

    // The window: the pane, and the character's name as type when there is no portrait.
    let (wx, wy, ww, wh) = window();
    let _ = write!(s, r#"<rect x="{wx}" y="{wy}" width="{ww}" height="{wh}" rx="3" fill="url(#pa)"/>"#);
    let character = c.main.map(|m| char_name(m.0));
    if !art {
        let t = character.clone().unwrap_or_else(|| c.name.clone());
        let ts = DISP.fit(64.0 * U, &t, ww - 16.0);
        let _ = write!(
            s,
            r#"<text x="{}" y="{}" fill="url(#ty)" {}>{}</text>"#,
            wx + 8.0,
            wy + wh - 6.0,
            DISP.attrs(ts),
            esc(&DISP.text(&t))
        );
    }

    // The line: the stock icon and the character, the season on the right.
    let ly = wy + wh + 8.0 * U;
    let _ = write!(s, r#"<rect x="{wx}" y="{ly}" width="{ww}" height="{LINE_H}" rx="2" fill="url(#ln)"/>"#);
    let ls = 12.0 * U;
    let lb = ly + LINE_H / 2.0 + ls * 0.36;
    let (sx, _, ss) = stock_box();
    let tx = if stock { sx + ss + 6.0 } else { wx + 8.0 };
    let season = PLAIN.clip(ls, &c.season_name, ww * 0.45);
    let _ = write!(
        s,
        r##"<text x="{}" y="{lb}" text-anchor="end" fill="#8a93a6" font-family="'Inter'" font-weight="400" font-size="{ls:.1}">{}</text>"##,
        wx + ww - 8.0,
        esc(&season)
    );
    let who = PLAIN.clip(ls, character.as_deref().unwrap_or("\u{2013}"), ww * 0.5);
    let _ = write!(s, r##"<text x="{tx}" y="{lb}" fill="#e9edf5" {}>{}</text>"##, PLAIN.attrs(ls), esc(&who));

    // The foot: the rating big, its label; the card number on the right.
    let fb = h - PAD - 9.0 * U;
    let big = 46.0 * U;
    let rating = format!("{}", c.rating.round() as i64);
    let _ = write!(s, r##"<text x="{}" y="{fb}" font-style="italic" fill="#e9edf5" {}>{}</text>"##, PAD + 12.0 * U, italic.attrs(big), esc(&rating));
    let rw = big * 0.42 * rating.chars().count() as f32;
    let _ = write!(
        s,
        r##"<text x="{}" y="{fb}" fill="#8a93a6" {}>{}</text>"##,
        PAD + 12.0 * U + rw + 8.0,
        LABEL.attrs(10.0 * U),
        esc(&LABEL.text("Rating"))
    );
    let cn = format!("{} / S{}", c.rank.map_or_else(|| "#\u{2013}".to_owned(), |r| format!("#{r}")), c.season_no);
    let cs = 11.0 * U;
    let cx = w - PAD - 12.0 * U;
    let _ = write!(
        s,
        r##"<text x="{cx}" y="{fb}" text-anchor="end" fill="#8a93a6" font-family="'{MONO}'" font-weight="500" font-size="{cs:.1}">{}</text>"##,
        esc(&cn)
    );
    let cnw = cn.chars().count() as f32 * cs * 0.6;
    let (dx, dy) = (cx - cnw - 10.0, fb - cs * 0.36);
    let _ = write!(s, r#"<rect x="{}" y="{}" width="8" height="8" fill="{}" transform="rotate(45 {dx} {dy})"/>"#, dx - 4.0, dy - 4.0, m.ink);
    s.push_str("</svg>");
    s
}

/// The SVG over the art: the window's ring and the medal.
fn top_svg(c: &Card) -> String {
    let (wx, wy, ww, wh) = window();
    let mut s = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}">"#);
    let _ = write!(s, r##"<rect x="{}" y="{}" width="{}" height="{}" rx="4" fill="none" stroke="#000" stroke-opacity="0.6" stroke-width="1"/>"##, wx - 2.5, wy - 2.5, ww + 5.0, wh + 5.0);
    let _ = write!(s, r##"<rect x="{}" y="{}" width="{}" height="{}" rx="3" fill="none" stroke="#fff" stroke-opacity="0.7" stroke-width="2"/>"##, wx - 1.0, wy - 1.0, ww + 2.0, wh + 2.0);
    if let Some((m, col)) = c.medal.as_ref().and_then(|m| medal_colors(m.place).map(|col| (m, col))) {
        let d = 50.0 * U;
        let (cx, cy) = (W as f32 - PAD - d / 2.0 + 2.0, PAD + d / 2.0 - 2.0);
        let _ = write!(
            s,
            r##"<defs><linearGradient id="rim" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{0}"/><stop offset="0.5" stop-color="{1}"/><stop offset="1" stop-color="{0}"/></linearGradient><radialGradient id="en" cx="0.38" cy="0.3" r="0.7"><stop offset="0" stop-color="{2}"/><stop offset="0.62" stop-color="{3}"/><stop offset="1" stop-color="{4}"/></radialGradient><linearGradient id="gl" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity="0.5"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></linearGradient></defs>"##,
            col[0], col[1], col[2], col[3], col[4]
        );
        let _ = write!(s, r##"<g transform="rotate(8 {cx} {cy})"><circle cx="{cx}" cy="{}" r="{}" fill="#000" fill-opacity="0.45"/>"##, cy + 4.0, d / 2.0);
        let _ = write!(s, r##"<circle cx="{cx}" cy="{cy}" r="{}" fill="url(#rim)" stroke="#000" stroke-opacity="0.55"/>"##, d / 2.0);
        let ri = d / 2.0 - 4.0 * U;
        let _ = write!(s, r#"<circle cx="{cx}" cy="{cy}" r="{ri}" fill="url(#en)"/>"#);
        let _ = write!(s, r#"<ellipse cx="{}" cy="{}" rx="{}" ry="{}" fill="url(#gl)"/>"#, cx - ri * 0.16, cy - ri * 0.5, ri * 0.6, ri * 0.34);
        let (bs, ss) = (22.0 * U, 10.0 * U);
        let place = m.place.to_string();
        let _ = write!(
            s,
            r#"<text x="{cx}" y="{}" text-anchor="middle" fill="{}" font-family="'{MONO}'" font-weight="500"><tspan font-size="{bs:.1}">{}</tspan><tspan font-size="{ss:.1}">{}</tspan></text>"#,
            cy + bs * 0.36,
            col[5],
            esc(&place),
            ordinal_suffix(m.place)
        );
        s.push_str("</g>");
    }
    s.push_str("</svg>");
    s
}

fn rasterise(svg: &str) -> Result<tiny_skia::Pixmap, String> {
    let png = crate::recap::image::render_png(svg)?;
    tiny_skia::Pixmap::decode_png(&png).map_err(|e| e.to_string())
}

/// Draws `pic` into `(x, y, w, h)`, scaled by `scale_of(pic) -> (scale, dx, dy)` and clipped
/// to the box.
fn draw_into(
    canvas: &mut tiny_skia::Pixmap,
    pic: &tiny_skia::Pixmap,
    clip: (f32, f32, f32, f32),
    scale: f32,
    at: (f32, f32),
) {
    let mut mask = tiny_skia::Mask::new(canvas.width(), canvas.height()).expect("mask");
    if let Some(rect) = tiny_skia::Rect::from_xywh(clip.0, clip.1, clip.2, clip.3) {
        let path = tiny_skia::PathBuilder::from_rect(rect);
        mask.fill_path(&path, tiny_skia::FillRule::Winding, true, tiny_skia::Transform::identity());
    }
    let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
    canvas.draw_pixmap(0, 0, pic.as_ref(), &paint, tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, at.0, at.1), Some(&mask));
}

/// The card's face as PNG, with the portrait and stock icon read from the art pack.
pub fn render(c: &Card, art: &crate::art::ArtConfig) -> Result<Vec<u8>, String> {
    let load = |kind: &str| {
        c.main
            .and_then(|m| crate::art::picture(art, m, kind))
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| tiny_skia::Pixmap::decode_png(&b).ok())
    };
    let css = load("css");
    let stock = load("stock");
    let mut canvas = rasterise(&base_svg(c, css.is_some(), stock.is_some()))?;
    if let Some(pic) = &css {
        // As `img.tc-pic`: 96% of the window's width, centred, from 2% above its top.
        let (wx, wy, ww, wh) = window();
        let scale = ww * 0.96 / pic.width() as f32;
        let x = wx + (ww - pic.width() as f32 * scale) / 2.0;
        draw_into(&mut canvas, pic, (wx, wy, ww, wh), scale, (x, wy - wh * 0.02));
    }
    if let Some(pic) = &stock {
        let (sx, sy, ss) = stock_box();
        let scale = ss / pic.width().max(pic.height()) as f32;
        draw_into(&mut canvas, pic, (sx, sy, ss, ss), scale, (sx, sy));
    }
    let top = rasterise(&top_svg(c))?;
    canvas.draw_pixmap(0, 0, top.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
    canvas.encode_png().map_err(|e| e.to_string())
}

// ---- the route ----------------------------------------------------------------------------

/// Rendered faces by digest, at most [`CACHE_CAP`]; when full the least recently used goes.
static CACHE: LazyLock<Mutex<Lru>> = LazyLock::new(Default::default);
const CACHE_CAP: usize = 512;
/// Renders running at once (security audit L3).
const MAX_RENDERS: usize = 2;

/// A small least-recently-used map: each entry keeps the tick of its last use.
#[derive(Default)]
struct Lru {
    map: HashMap<String, (Arc<Vec<u8>>, u64)>,
    tick: u64,
}

impl Lru {
    fn get(&mut self, key: &str) -> Option<Arc<Vec<u8>>> {
        self.tick += 1;
        let tick = self.tick;
        self.map.get_mut(key).map(|e| {
            e.1 = tick;
            e.0.clone()
        })
    }

    fn insert(&mut self, key: String, value: Arc<Vec<u8>>, cap: usize) {
        self.tick += 1;
        if !self.map.contains_key(&key) && self.map.len() >= cap {
            if let Some(old) = self.map.iter().min_by_key(|(_, e)| e.1).map(|(k, _)| k.clone()) {
                self.map.remove(&old);
            }
        }
        self.map.insert(key, (value, self.tick));
    }
}

/// One render per face at a time: later requests for it wait and read the cache.
static INFLIGHT: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);

/// Takes a face's entry out of [`INFLIGHT`] when its holder is done (or dropped).
struct Leave<'a>(&'a str, &'a Arc<tokio::sync::Mutex<()>>);

impl Drop for Leave<'_> {
    fn drop(&mut self) {
        let mut m = INFLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        if m.get(self.0).is_some_and(|l| Arc::ptr_eq(l, self.1)) {
            m.remove(self.0);
        }
    }
}

/// `GET /cards/{account}/{season}.png`: the card's face. 404 without a ladder, without an art
/// pack (never a card with a hole in it), for a player with no card that season, or an
/// anonymised one. Same-origin, cached for five minutes with the digest of everything it shows
/// as its ETag (a changed rank or rating is a new tag).
pub async fn face(
    State(state): State<AppState>,
    Path((account, file)): Path<(i64, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let none = || ApiError::new(StatusCode::NOT_FOUND, "no such card");
    let cfg = state.cfg.ladder.as_ref().ok_or_else(none)?;
    let art = state.cfg.art.clone().ok_or_else(none)?;
    let pack = crate::art::version(&art).ok_or_else(none)?;
    let season: i64 = file
        .strip_suffix(".png")
        .filter(|n| !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse().ok())
        .ok_or_else(none)?;
    let mut conn = state.db.acquire().await?;
    let c = card(&state.db, &mut conn, cfg, account, season).await?.ok_or_else(none)?;
    drop(conn);
    let digest = c.digest(&pack);
    serve_png(&headers, &digest, move || render(&c, &art)).await
}

/// Answers a face drawn by `draw`, with `digest` (of everything it shows) as its ETag: 304 when
/// `If-None-Match` names it, else from the cache or drawn once ([`rendered`]). Same-origin, cached
/// for five minutes. Shared by every drawn face (player cards, `crate::movecards`), so the cache
/// and the render slots are shared too.
pub(crate) async fn serve_png<F>(headers: &HeaderMap, digest: &str, draw: F) -> Result<Response, ApiError>
where
    F: FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
{
    let tag = format!("\"{digest}\"");
    let head = [
        (header::CACHE_CONTROL, "public, max-age=300".to_owned()),
        (header::ETAG, tag.clone()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        (header::HeaderName::from_static("cross-origin-resource-policy"), "same-origin".to_owned()),
    ];
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').map(str::trim).any(|t| t == "*" || t.trim_start_matches("W/") == tag));
    if matches {
        return Ok((StatusCode::NOT_MODIFIED, head).into_response());
    }
    let key = tag.clone();
    let cached = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key);
    let png = match cached {
        Some(p) => p,
        None => rendered(key, draw).await?,
    };
    Ok((head, [(header::CONTENT_TYPE, "image/png".to_owned())], (*png).clone()).into_response())
}

/// Renders a face once (single flight per face, [`MAX_RENDERS`] at once) and caches it.
async fn rendered<F>(key: String, draw: F) -> Result<Arc<Vec<u8>>, ApiError>
where
    F: FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
{
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_RENDERS);
    let lock = INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).entry(key.clone()).or_default().clone();
    let _leave = Leave(&key, &lock);
    let _one = lock.lock().await;
    // Whoever held the lock before may have rendered it.
    let cached = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key);
    if let Some(p) = cached {
        return Ok(p);
    }
    let _slot = SLOTS.acquire().await.map_err(ApiError::internal)?;
    let png = tokio::task::spawn_blocking(draw)
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    let png = Arc::new(png);
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), png.clone(), CACHE_CAP);
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Security audit L3: a full cache drops its least recently used face, not everything.
    #[test]
    fn the_face_cache_evicts_the_least_recently_used() {
        let mut lru = Lru::default();
        let v = |n: u8| Arc::new(vec![n]);
        lru.insert("a".into(), v(1), 2);
        lru.insert("b".into(), v(2), 2);
        assert!(lru.get("a").is_some());
        lru.insert("c".into(), v(3), 2);
        assert!(lru.get("b").is_none(), "b was least recently used");
        assert_eq!(lru.get("a").as_deref(), Some(&vec![1]));
        assert_eq!(lru.get("c").as_deref(), Some(&vec![3]));
        lru.insert("c".into(), v(4), 2);
        assert_eq!(lru.map.len(), 2);
    }

    #[test]
    fn frames_and_rarities_follow_the_rank_and_the_foil() {
        assert_eq!(Frame::of(Some(1)), Frame::Gold);
        assert_eq!(Frame::of(Some(3)), Frame::Gold);
        assert_eq!(Frame::of(Some(4)), Frame::Silver);
        assert_eq!(Frame::of(Some(10)), Frame::Silver);
        assert_eq!(Frame::of(Some(11)), Frame::Copper);
        assert_eq!(Frame::of(None), Frame::Copper);
        assert_eq!(Rarity::of(Frame::Copper, false), Rarity::Common);
        assert_eq!(Rarity::of(Frame::Silver, false), Rarity::Rare);
        assert_eq!(Rarity::of(Frame::Gold, false), Rarity::Ultra);
        assert_eq!(Rarity::of(Frame::Copper, true), Rarity::Secret);
        assert_eq!(serde_json::to_string(&Rarity::Ultra).unwrap(), "\"ultra\"");
    }

    #[test]
    fn suffixes() {
        assert_eq!([1, 2, 3, 4, 11, 12, 13, 21].map(ordinal_suffix), ["st", "nd", "rd", "th", "th", "th", "th", "st"]);
    }
}
