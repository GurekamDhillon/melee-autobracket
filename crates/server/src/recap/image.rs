//! Share images of a recap's panels: one SVG per panel, drawn like the viewer (`recap.js`) and
//! rasterised with resvg. The fonts are the embedded TTFs only (never the host's), so an image
//! comes out byte for byte the same on every machine. Text is labels and numbers only.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, OnceLock};

use super::{Card, Panel, PanelKind};

// The viewer's palette (recap.css).
const BG: &str = "#0a0c0e";
const RULE: &str = "#1b1f24";
const GRID: &str = "#22272e";
const LINE: &str = "#2a3038";
const CHART: &str = "#3a4250";
const TEXT: &str = "#e9edf5";
const TEXT2: &str = "#8a93a6";
const MUTED: &str = "#6b7480";
const ACCENT: &str = "#ff5a36";

/// The bundled faces (the site's), as their name tables call them.
const DISPLAY: &str = "Barlow Condensed";
const MONO: &str = "Hasklig";
const SANS: &str = "Inter";
const FACES: [&[u8]; 5] = [
    include_bytes!("../../assets/fonts/raster/barlow-condensed-700.ttf"),
    include_bytes!("../../assets/fonts/raster/hasklig-400.ttf"),
    include_bytes!("../../assets/fonts/raster/hasklig-500.ttf"),
    include_bytes!("../../assets/fonts/raster/inter-400.ttf"),
    include_bytes!("../../assets/fonts/raster/inter-600.ttf"),
];

/// Display names longer than this are cut before layout (and then fitted with an ellipsis).
const MAX_NAME: usize = 64;
/// [`Font::fit`] never shrinks text below this size.
const MIN_SIZE: f32 = 12.0;

const CREDIT: &str = "Data from Lunar Melee (lunarmelee.com)";
const DASH: &str = "\u{2013}";
const MINUS: &str = "\u{2212}";

/// The two image sizes: a portrait card for stories and posts, and the link-unfurl card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageSize {
    /// 1080×1350.
    Story,
    /// 1200×630.
    Unfurl,
}

impl ImageSize {
    pub fn dims(self) -> (u32, u32) {
        match self {
            ImageSize::Story => (1080, 1350),
            ImageSize::Unfurl => (1200, 630),
        }
    }

    /// The name used in cache file names and in `?size=`.
    pub fn as_str(self) -> &'static str {
        match self {
            ImageSize::Story => "story",
            ImageSize::Unfurl => "unfurl",
        }
    }
}

/// What a panel image is drawn from: the recap's cards (viewer-first), the viewer, display
/// names by account id, and the season's name.
pub struct ImageCtx<'a> {
    pub cards: &'a [Card],
    pub viewer: i64,
    pub names: &'a HashMap<i64, String>,
    pub season: Option<&'a str>,
}

// ---- fonts and rasterising ---------------------------------------------------------------------

fn fontdb() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        for face in FACES {
            db.load_font_data(face.to_vec());
        }
        Arc::new(db)
    })
    .clone()
}

fn options() -> usvg::Options<'static> {
    usvg::Options {
        fontdb: fontdb(),
        font_family: SANS.to_owned(),
        // Nothing is ever loaded from outside the SVG.
        resources_dir: None,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    }
}

/// Rasterises `svg` to PNG bytes at its own width and height.
pub fn render_png(svg: &str) -> Result<Vec<u8>, String> {
    let tree = usvg::Tree::from_str(svg, &options()).map_err(|e| e.to_string())?;
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height()).ok_or("empty image")?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    pixmap.encode_png().map_err(|e| e.to_string())
}

#[derive(Clone, Copy)]
struct Font {
    family: &'static str,
    weight: u16,
    /// Letter spacing as a fraction of the size.
    spacing: f32,
    upper: bool,
}

/// The viewer's display face: Barlow Condensed 700, uppercase.
const DISP: Font = Font {
    family: DISPLAY,
    weight: 700,
    spacing: 0.0,
    upper: true,
};
/// The viewer's small uppercase labels (mono, as `.rc-label`).
const LABEL: Font = Font {
    family: MONO,
    weight: 500,
    spacing: 0.12,
    upper: true,
};
/// Plain text: chips and footers.
const PLAIN: Font = Font {
    family: SANS,
    weight: 600,
    spacing: 0.0,
    upper: false,
};
/// The credit, mono as on the page.
const CREDIT_FONT: Font = Font {
    family: MONO,
    weight: 500,
    spacing: 0.04,
    upper: false,
};

impl Font {
    fn text(self, s: &str) -> String {
        if self.upper {
            s.to_uppercase()
        } else {
            s.to_owned()
        }
    }

    fn attrs(self, size: f32) -> String {
        // Quoted: an unquoted family name may not contain a token that starts with a digit.
        let mut a = format!(
            r#"font-family="'{}'" font-weight="{}" font-size="{size:.1}""#,
            self.family, self.weight
        );
        if self.spacing != 0.0 {
            let _ = write!(a, r#" letter-spacing="{:.2}""#, self.spacing * size);
        }
        a
    }

    /// The inked width of `s` at `size`, laid out by usvg against the embedded fonts.
    fn width(self, size: f32, s: &str) -> f32 {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10000" height="2000"><text x="0" y="1000" {} xml:space="preserve">{}</text></svg>"#,
            self.attrs(size),
            esc(&self.text(s)),
        );
        usvg::Tree::from_str(&svg, &options())
            .ok()
            .and_then(|t| t.root().abs_bounding_box().map(|r| r.width()))
            .unwrap_or(0.0)
    }

    /// `size`, or smaller so that `s` fits in `max` pixels.
    fn fit(self, size: f32, s: &str, max: f32) -> f32 {
        let w = self.width(size, s);
        if w <= max {
            size
        } else {
            (size * max / w).floor().max(MIN_SIZE)
        }
    }

    /// `s`, cut short with an ellipsis so that it fits in `max` pixels at `size`.
    fn clip(self, size: f32, s: &str, max: f32) -> String {
        if self.width(size, s) <= max {
            return s.to_owned();
        }
        let chars: Vec<char> = s.chars().collect();
        let (mut lo, mut hi) = (0, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let t: String = chars[..mid]
                .iter()
                .collect::<String>()
                .trim_end()
                .to_owned()
                + "\u{2026}";
            if self.width(size, &t) <= max {
                lo = mid
            } else {
                hi = mid - 1
            }
        }
        chars[..lo].iter().collect::<String>().trim_end().to_owned() + "\u{2026}"
    }
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

// ---- the SVG -------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Anchor {
    Start,
    Middle,
    End,
}

struct Svg {
    w: f32,
    h: f32,
    out: String,
}

impl Svg {
    fn new(size: ImageSize) -> Self {
        let (w, h) = size.dims();
        let mut out = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#
        );
        let _ = write!(out, r#"<rect width="{w}" height="{h}" fill="{BG}"/>"#);
        Svg {
            w: w as f32,
            h: h as f32,
            out,
        }
    }

    fn finish(mut self) -> String {
        self.out.push_str("</svg>");
        self.out
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, font: Font, size: f32, x: f32, y: f32, fill: &str, anchor: Anchor, s: &str) {
        let a = match anchor {
            Anchor::Start => "",
            Anchor::Middle => r#" text-anchor="middle""#,
            Anchor::End => r#" text-anchor="end""#,
        };
        let _ = write!(
            self.out,
            r#"<text x="{x:.1}" y="{y:.1}" {}{a} fill="{fill}" xml:space="preserve">{}</text>"#,
            font.attrs(size),
            esc(&font.text(s)),
        );
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: &str) {
        let _ = write!(
            self.out,
            r#"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" fill="{fill}"/>"#
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn line(
        &mut self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        stroke: &str,
        width: f32,
        dash: Option<f32>,
    ) {
        let d = dash
            .map(|d| format!(r#" stroke-dasharray="{d} {d}""#))
            .unwrap_or_default();
        let _ = write!(
            self.out,
            r#"<line x1="{x1:.1}" y1="{y1:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="{stroke}" stroke-width="{width}"{d}/>"#
        );
    }

    fn polyline(&mut self, pts: &str, stroke: &str, width: f32) {
        let _ = write!(
            self.out,
            r#"<polyline points="{pts}" fill="none" stroke="{stroke}" stroke-width="{width}" stroke-linejoin="round" stroke-linecap="round"/>"#
        );
    }

    fn circle(&mut self, (x, y): (f32, f32), r: f32, fill: &str) {
        let _ = write!(
            self.out,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="{r}" fill="{fill}"/>"#
        );
    }

    /// "MELEE.RS" with the accent full stop, right-aligned at `x`.
    fn wordmark(&mut self, size: f32, x: f32, y: f32, fill: &str) {
        let _ = write!(
            self.out,
            r#"<text x="{x:.1}" y="{y:.1}" {} letter-spacing="{:.1}" text-anchor="end" fill="{fill}">MELEE<tspan fill="{ACCENT}">.</tspan>RS</text>"#,
            DISP.attrs(size),
            0.02 * size,
        );
    }

    /// A chip: a rounded outline around small text. Returns its width.
    fn chip(&mut self, x: f32, y: f32, size: f32, s: &str) -> f32 {
        let pad = size * 0.55;
        let h = size * 1.75;
        let w = PLAIN.width(size, s) + 2.0 * pad;
        let _ = write!(
            self.out,
            r#"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="{:.1}" fill="none" stroke="{LINE}" stroke-width="2"/>"#,
            size * 0.4,
        );
        self.text(
            PLAIN,
            size,
            x + pad,
            y + h * 0.5 + size * 0.36,
            TEXT2,
            Anchor::Start,
            s,
        );
        w
    }

    /// A chip "a → b", the arrow drawn (the bundled fonts have no arrow glyph).
    fn arrow_chip(&mut self, x: f32, y: f32, size: f32, a: &str, b: &str) -> f32 {
        let pad = size * 0.55;
        let h = size * 1.75;
        let gap = size * 0.4;
        let arrow = size * 0.9;
        let (wa, wb) = (PLAIN.width(size, a), PLAIN.width(size, b));
        let w = wa + wb + arrow + 2.0 * gap + 2.0 * pad;
        let _ = write!(
            self.out,
            r#"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="{:.1}" fill="none" stroke="{LINE}" stroke-width="2"/>"#,
            size * 0.4,
        );
        let base = y + h * 0.5 + size * 0.36;
        self.text(PLAIN, size, x + pad, base, TEXT2, Anchor::Start, a);
        let ax = x + pad + wa + gap;
        let ay = y + h * 0.5;
        let hd = size * 0.25;
        let sw = (size * 0.09).max(1.5);
        let _ = write!(
            self.out,
            r#"<path d="M{ax:.1} {ay:.1}H{:.1}M{:.1} {:.1}L{:.1} {ay:.1}L{:.1} {:.1}" fill="none" stroke="{TEXT2}" stroke-width="{sw:.1}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            ax + arrow,
            ax + arrow - hd,
            ay - hd,
            ax + arrow,
            ax + arrow - hd,
            ay + hd,
        );
        self.text(PLAIN, size, ax + arrow + gap, base, TEXT2, Anchor::Start, b);
        w
    }
}

// ---- charts --------------------------------------------------------------------------------

/// A chart's box: the series' frames span `x..x+w`, win% 1..0 spans `y+pad..y+h-pad`.
#[derive(Clone, Copy)]
struct Box2 {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pad: f32,
}

impl Box2 {
    fn at(self, series: &[(i32, f32)], frame: i32, p: f32) -> (f32, f32) {
        let f0 = series[0].0;
        let span = (series[series.len() - 1].0 - f0).max(1) as f32;
        (
            self.x + (frame - f0) as f32 / span * self.w,
            self.y + self.pad + (1.0 - p) * (self.h - 2.0 * self.pad),
        )
    }

    /// The polyline points of `series`, or of its frames in `from..=to`.
    fn points(self, series: &[(i32, f32)], range: Option<(i32, i32)>) -> String {
        let mut out = String::new();
        for &(f, p) in series {
            if range.is_some_and(|(a, b)| f < a || f > b) {
                continue;
            }
            let (x, y) = self.at(series, f, p);
            if !out.is_empty() {
                out.push(' ');
            }
            let _ = write!(out, "{x:.1},{y:.1}");
        }
        out
    }

    fn point(self, series: &[(i32, f32)], frame: i32) -> (f32, f32) {
        self.at(series, frame, value_at(series, frame))
    }

    fn midline(self, s: &mut Svg, width: f32, dash: f32) {
        let y = self.y + self.h / 2.0;
        s.line(self.x, y, self.x + self.w, y, GRID, width, Some(dash));
    }
}

/// The viewer's win% at `frame`: the last point at or before it.
fn value_at(series: &[(i32, f32)], frame: i32) -> f32 {
    let mut v = series[0].1;
    for &(f, p) in series {
        if f > frame {
            break;
        }
        v = p;
    }
    v
}

// ---- words and numbers -----------------------------------------------------------------

const STAGE_SHORT: [(i64, &str); 6] = [
    (2, "FoD"),
    (3, "PS"),
    (8, "YS"),
    (28, "DL"),
    (31, "BF"),
    (32, "FD"),
];

fn stage_short(id: i64) -> String {
    STAGE_SHORT
        .iter()
        .find(|(k, _)| *k == id)
        .map_or_else(|| id.to_string(), |(_, v)| (*v).to_owned())
}

fn fact_short(label: &str) -> &str {
    match label {
        "Longest game" => "Longest",
        "Damage taken \u{b7} win" => "Dmg taken \u{b7} win",
        // Recaps built before the label became one.
        "Most damage taken in a win" => "Dmg taken \u{b7} win",
        l => l,
    }
}

fn pct(p: f32) -> String {
    format!("{}%", (p * 100.0).round() as i64)
}

fn signed(n: i64, unit: &str) -> String {
    let sign = if n > 0 {
        "+"
    } else if n < 0 {
        MINUS
    } else {
        ""
    };
    format!("{sign}{}{unit}", n.abs())
}

fn clock(frame: i32) -> String {
    let s = frame.max(0) / 60;
    format!("{}:{:02}", s / 60, s % 60)
}

fn score(s: [u8; 2]) -> String {
    format!("{}{DASH}{}", s[0], s[1])
}

fn pair<T: Copy>(xs: [Option<T>; 2], f: impl Fn(T) -> String) -> String {
    match xs {
        [Some(a), Some(b)] => format!("{}{DASH}{}", f(a), f(b)),
        _ => DASH.to_owned(),
    }
}

impl ImageCtx<'_> {
    /// A display name, cut to [`MAX_NAME`] characters before any layout sees it.
    fn name(&self, id: i64) -> String {
        match self.names.get(&id) {
            Some(n) => n.chars().take(MAX_NAME).collect(),
            None => format!("player {id}"),
        }
    }

    fn where_(&self) -> String {
        match self.season {
            Some(s) => format!("Ladder \u{b7} {s}"),
            None => "Ladder".to_owned(),
        }
    }

    fn result(&self) -> Option<&Card> {
        self.cards.iter().find(|c| matches!(c, Card::Result { .. }))
    }

    fn opponent(&self) -> i64 {
        match self.result() {
            Some(Card::Result { opponent, .. }) => *opponent,
            _ => 0,
        }
    }

    fn games(&self) -> Vec<&Card> {
        self.cards
            .iter()
            .filter(|c| matches!(c, Card::Game { .. }))
            .collect()
    }

    fn series_of(&self, game_no: i64) -> Option<&[(i32, f32)]> {
        self.cards.iter().find_map(|c| match c {
            Card::Game {
                game_no: n,
                series: Some(s),
                ..
            } if *n == game_no && !s.is_empty() => Some(&s[..]),
            _ => None,
        })
    }

    fn turning(&self) -> Option<(i64, i32)> {
        self.cards.iter().find_map(|c| match c {
            Card::Turning { game_no, frame, .. } => Some((*game_no, *frame)),
            _ => None,
        })
    }
}

fn game_result(state: &str, winner_side: Option<i64>) -> String {
    if state != "counted" {
        return state.to_owned();
    }
    match winner_side {
        Some(0) => "W".into(),
        Some(1) => "L".into(),
        _ => DASH.into(),
    }
}

// ---- panels ----------------------------------------------------------------------------------

/// How the Result panel draws the viewer's peak danger per game (from `set_danger`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DangerStyle {
    /// A: a second line on the win% chart's own axis.
    Line,
    /// B: a thin strip of its own under the win% line.
    Strip,
}

/// The style the share images use. Both are kept until the owner picks one.
pub const DANGER_STYLE: DangerStyle = DangerStyle::Line;

/// The SVG of one panel at `size`. `panel` comes from [`super::panels`] over `ctx.cards`.
pub fn panel_svg(ctx: &ImageCtx, panel: &Panel, size: ImageSize) -> String {
    panel_svg_styled(ctx, panel, size, DANGER_STYLE)
}

/// [`panel_svg`] with the danger drawn in `style`: for rendering both variants side by side.
pub fn panel_svg_styled(
    ctx: &ImageCtx,
    panel: &Panel,
    size: ImageSize,
    style: DangerStyle,
) -> String {
    let mut s = Svg::new(size);
    let story = size == ImageSize::Story;
    let cards: Vec<&Card> = panel
        .cards
        .iter()
        .filter_map(|&i| ctx.cards.get(i))
        .collect();
    let seg = match (panel.kind, cards.first()) {
        (PanelKind::Turning, Some(Card::Turning { game_no, .. })) => format!("Game {game_no}"),
        _ => ctx.where_(),
    };
    let credit = match panel.kind {
        PanelKind::Result => result_panel(ctx, &cards, &mut s, story, &seg, style),
        PanelKind::Turning => turning_panel(ctx, &cards, &mut s, story),
        PanelKind::Swings => swings_panel(ctx, &cards, &mut s, story),
        PanelKind::Openings => openings_panel(ctx, &cards, &mut s, story),
        PanelKind::Games => games_panel(ctx, &cards, &mut s, story),
        PanelKind::Summary => summary_panel(ctx, &cards, &mut s, story),
    };
    // The head: where (or the game) on the left, the wordmark on the right. The Result
    // unfurl writes its own longer label.
    let m = margin(story);
    let (ly, lsize, wsize) = if story {
        (110.0, 26.0, 46.0)
    } else {
        (78.0, 22.0, 38.0)
    };
    if !(panel.kind == PanelKind::Result && !story) {
        let room = s.w - 2.0 * m - DISP.width(wsize, "MELEE.RS") - 40.0;
        let seg = LABEL.clip(lsize, &seg, room);
        s.text(LABEL, lsize, m, ly, MUTED, Anchor::Start, &seg);
    }
    s.wordmark(wsize, s.w - m, ly + wsize * 0.18, TEXT);
    if let Some(Credit { y, fill }) = credit {
        let size = if story { 20.0 } else { 16.0 };
        let (x, anchor) = if fill == BG {
            (s.w - m, Anchor::End)
        } else {
            (m, Anchor::Start)
        };
        s.text(CREDIT_FONT, size, x, y, fill, anchor, CREDIT);
    }
    s.finish()
}

/// Where the win% credit goes, if the panel shows win%.
struct Credit {
    y: f32,
    fill: &'static str,
}

fn margin(story: bool) -> f32 {
    if story {
        70.0
    } else {
        60.0
    }
}

fn bottom_credit(s: &Svg, story: bool) -> Credit {
    Credit {
        y: s.h - if story { 56.0 } else { 34.0 },
        fill: MUTED,
    }
}

/// Result: the score, every charted game's line side by side, the rating band.
fn result_panel(
    ctx: &ImageCtx,
    cards: &[&Card],
    s: &mut Svg,
    story: bool,
    seg: &str,
    style: DangerStyle,
) -> Option<Credit> {
    let Some(Card::Result {
        won,
        score: sc,
        opponent,
        rating_before,
        rating_after,
        set_danger,
        ..
    }) = cards.first()
    else {
        return None;
    };
    let m = margin(story);
    let iw = s.w - 2.0 * m;
    let word = if *won { "Won" } else { "Lost" };
    let delta = signed((rating_after - rating_before).round() as i64, "");
    let rating = format!("{}", rating_after.round() as i64);
    let games = ctx.games();
    let charted = games
        .iter()
        .any(|g| matches!(g, Card::Game { series: Some(x), .. } if !x.is_empty()));
    let turning = ctx.turning();
    let vs = format!("vs {}", ctx.name(*opponent));
    let danger: Option<&[f32]> = set_danger
        .as_deref()
        .filter(|d| !d.is_empty() && d.iter().all(|p| p.is_finite()));
    // The chart's area: the win% box, and the danger strip under it in style B.
    let strip = danger.is_some() && style == DangerStyle::Strip;
    let drawn = charted || danger.is_some();

    let chart = |s: &mut Svg, b: Box2, stroke: f32, dot: f32, rule: f32| {
        let seg_w = b.w / games.len() as f32;
        for (i, g) in games.iter().enumerate() {
            let x0 = b.x + i as f32 * seg_w;
            if i > 0 {
                s.line(x0, b.y + 2.0, x0, b.y + b.h - 2.0, RULE, rule, None);
            }
            let Card::Game {
                game_no,
                series: Some(series),
                ..
            } = g
            else {
                continue;
            };
            if series.is_empty() {
                continue;
            }
            let gb = Box2 {
                x: x0 + seg_w * 0.03,
                w: seg_w * 0.94,
                ..b
            };
            s.polyline(&gb.points(series, None), CHART, stroke);
            if let Some((tg, frame)) = turning {
                if tg == *game_no {
                    s.circle(gb.point(series, frame), dot, ACCENT);
                }
            }
        }
    };
    // The viewer's peak danger per game: one point per value, at its game's slot when every
    // game has one, else spread evenly. Style A on the chart's own axis; style B in `strip`.
    let danger_line =
        |s: &mut Svg, b: Box2, strip_box: Option<Box2>, stroke: f32, dot: f32, lsize: f32| {
            let Some(d) = danger else { return };
            // With a value for every game, this is the middle of each game's slot.
            let n = d.len();
            let slot = |i: usize| (i as f32 + 0.5) / n as f32;
            let on = strip_box.unwrap_or(b);
            if let Some(sb) = strip_box {
                let seg_w = sb.w / games.len().max(1) as f32;
                for i in 1..games.len() {
                    let x = sb.x + i as f32 * seg_w;
                    s.line(x, sb.y + 2.0, x, sb.y + sb.h - 2.0, RULE, 2.0, None);
                }
                sb.midline(s, 2.0, 6.0);
                s.text(
                    LABEL,
                    lsize,
                    sb.x + sb.w,
                    sb.y + lsize * 0.8,
                    MUTED,
                    Anchor::End,
                    "Danger",
                );
            } else {
                s.text(
                    LABEL,
                    lsize,
                    b.x + b.w,
                    b.y - lsize * 0.55,
                    ACCENT,
                    Anchor::End,
                    "Danger",
                );
            }
            let pts: Vec<(f32, f32)> = d
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    (
                        on.x + slot(i) * on.w,
                        on.y + on.pad + (1.0 - p.clamp(0.0, 1.0)) * (on.h - 2.0 * on.pad),
                    )
                })
                .collect();
            if pts.len() > 1 {
                let mut line = String::new();
                for (x, y) in &pts {
                    if !line.is_empty() {
                        line.push(' ');
                    }
                    let _ = write!(line, "{x:.1},{y:.1}");
                }
                s.polyline(&line, ACCENT, stroke);
            }
            for p in pts {
                s.circle(p, dot, ACCENT);
            }
        };

    if story {
        let label = LABEL.clip(30.0, &vs, iw);
        s.text(LABEL, 30.0, m, 215.0, MUTED, Anchor::Start, &label);
        let big = DISP.fit(DISP.fit(300.0, word, iw), &score(*sc), iw);
        s.text(DISP, big, m, 480.0, TEXT, Anchor::Start, word);
        s.text(
            DISP,
            big,
            m,
            480.0 + big * 0.9,
            TEXT,
            Anchor::Start,
            &score(*sc),
        );
        if drawn {
            let b = Box2 {
                x: m,
                y: if strip { 800.0 } else { 820.0 },
                w: iw,
                h: if strip { 156.0 } else { 190.0 },
                pad: 10.0,
            };
            chart(s, b, 6.0, 13.0, 2.0);
            let sb = strip.then_some(Box2 {
                x: m,
                y: 968.0,
                w: iw,
                h: 62.0,
                pad: 6.0,
            });
            danger_line(
                s,
                b,
                sb,
                if strip { 3.5 } else { 4.5 },
                if strip { 6.0 } else { 9.0 },
                20.0,
            );
            let seg_w = iw / games.len() as f32;
            for (i, g) in games.iter().enumerate() {
                if let Card::Game { game_no, .. } = g {
                    let x = m + (i as f32 + 0.5) * seg_w;
                    s.text(
                        LABEL,
                        24.0,
                        x,
                        1056.0,
                        MUTED,
                        Anchor::Middle,
                        &format!("G{game_no}"),
                    );
                }
            }
        }
        // The band.
        let top = 1140.0;
        s.rect(0.0, top, s.w, s.h - top, ACCENT);
        s.text(LABEL, 24.0, m, top + 56.0, BG, Anchor::Start, "Rating");
        s.text(DISP, 124.0, m - 4.0, s.h - 44.0, BG, Anchor::Start, &rating);
        s.text(DISP, 100.0, s.w - m, s.h - 44.0, BG, Anchor::End, &delta);
        drawn.then_some(Credit {
            y: 1102.0,
            fill: MUTED,
        })
    } else {
        let wsize = 38.0;
        let room = iw - DISP.width(wsize, "MELEE.RS") - 40.0;
        let head = LABEL.clip(22.0, &format!("{seg} \u{b7} {vs}"), room);
        s.text(LABEL, 22.0, m, 78.0, MUTED, Anchor::Start, &head);
        let line = format!("{word} {}", score(*sc));
        let big = DISP.fit(230.0, &line, iw);
        s.text(DISP, big, m - 4.0, 300.0, TEXT, Anchor::Start, &line);
        if drawn {
            let b = Box2 {
                x: m,
                y: if strip { 330.0 } else { 340.0 },
                w: iw,
                h: if strip { 136.0 } else { 180.0 },
                pad: 8.0,
            };
            chart(s, b, 6.0, 12.0, 2.0);
            let sb = strip.then_some(Box2 {
                x: m,
                y: 476.0,
                w: iw,
                h: 58.0,
                pad: 5.0,
            });
            danger_line(
                s,
                b,
                sb,
                if strip { 3.0 } else { 4.0 },
                if strip { 5.5 } else { 8.0 },
                16.0,
            );
        }
        let top = 552.0;
        s.rect(0.0, top, s.w, s.h - top, ACCENT);
        let base = s.h - 20.0;
        s.text(DISP, 62.0, m, base, BG, Anchor::Start, &rating);
        let x = m + DISP.width(62.0, &rating) + 28.0;
        s.text(DISP, 62.0, x, base, BG, Anchor::Start, &delta);
        drawn.then_some(Credit {
            y: base - 8.0,
            fill: BG,
        })
    }
}

/// Turning point: the game's line with the low marked, the low, stocks behind and the clock.
fn turning_panel(ctx: &ImageCtx, cards: &[&Card], s: &mut Svg, story: bool) -> Option<Credit> {
    let Some(Card::Turning {
        game_no,
        frame,
        p_winner,
        stocks_behind,
        ..
    }) = cards.first()
    else {
        return None;
    };
    let m = margin(story);
    let series = ctx.series_of(*game_no);
    let mut chips = Vec::new();
    if *stocks_behind > 0 {
        let unit = if *stocks_behind == 1 {
            "stock"
        } else {
            "stocks"
        };
        chips.push(format!("{MINUS}{stocks_behind} {unit}"));
    }
    chips.push(clock(*frame));
    let draw = |s: &mut Svg, b: Box2, stroke: f32, dot: f32| {
        if let Some(series) = series {
            b.midline(s, 2.0, 10.0);
            s.polyline(&b.points(series, None), TEXT, stroke);
            s.circle(b.point(series, *frame), dot, ACCENT);
        }
    };
    if story {
        let iw = s.w - 2.0 * m;
        s.text(
            LABEL,
            30.0,
            m,
            215.0,
            MUTED,
            Anchor::Start,
            "Win probability",
        );
        draw(
            s,
            Box2 {
                x: m,
                y: 255.0,
                w: iw,
                h: 560.0,
                pad: 16.0,
            },
            6.0,
            16.0,
        );
        s.text(
            DISP,
            250.0,
            m - 6.0,
            1060.0,
            ACCENT,
            Anchor::Start,
            &pct(*p_winner),
        );
        let mut x = m;
        for c in &chips {
            x += s.chip(x, 1100.0, 30.0, c) + 14.0;
        }
    } else {
        s.text(
            LABEL,
            22.0,
            m,
            150.0,
            MUTED,
            Anchor::Start,
            "Win probability",
        );
        s.text(
            DISP,
            210.0,
            m - 5.0,
            350.0,
            ACCENT,
            Anchor::Start,
            &pct(*p_winner),
        );
        let mut x = m;
        for c in &chips {
            x += s.chip(x, 390.0, 24.0, c) + 12.0;
        }
        draw(
            s,
            Box2 {
                x: 540.0,
                y: 120.0,
                w: s.w - 540.0 - m,
                h: 420.0,
                pad: 12.0,
            },
            5.0,
            13.0,
        );
    }
    Some(bottom_credit(s, story))
}

/// Openings: the viewer's best and worst conversion: its game and clock, a kill chip, the damage
/// done against the damage expected, as numbers and as the Openings tab's bars (expected the
/// wide bar behind, actual the narrow one on top).
fn openings_panel(_ctx: &ImageCtx, cards: &[&Card], s: &mut Svg, story: bool) -> Option<Credit> {
    let m = margin(story);
    let iw = s.w - 2.0 * m;
    let openings: Vec<(i64, i32, f32, f32, bool, bool)> = cards
        .iter()
        .filter_map(|c| match c {
            Card::Opening {
                game_no,
                frame,
                damage,
                expected,
                kill,
                best,
            } => Some((*game_no, *frame, *damage, *expected, *kill, *best)),
            _ => None,
        })
        .collect();
    if openings.is_empty() {
        return None;
    }
    s.text(
        LABEL,
        if story { 30.0 } else { 22.0 },
        m,
        if story { 215.0 } else { 140.0 },
        MUTED,
        Anchor::Start,
        "Openings",
    );
    let max = openings
        .iter()
        .map(|o| o.2.max(o.3))
        .fold(10.0f32, f32::max);
    let n = openings.len() as f32;
    for (i, &(game_no, frame, damage, expected, kill, best)) in openings.iter().enumerate() {
        // One block per opening: a row on the story, a column on the unfurl.
        let (x, top, w) = if story {
            (m, 270.0 + i as f32 * 500.0, iw)
        } else {
            let w = (iw - 60.0 * (n - 1.0)) / n;
            (m + i as f32 * (w + 60.0), 190.0, w)
        };
        // (head, chip, column label, number, bar height)
        let (hsize, csize, ksize, bsize, bar) = if story {
            (28.0, 30.0, 22.0, 190.0, 44.0)
        } else {
            (20.0, 22.0, 16.0, 136.0, 34.0)
        };
        if story {
            s.line(x, top, x + w, top, RULE, 2.0, None);
        } else if i > 0 {
            s.line(x - 30.0, top - 10.0, x - 30.0, 560.0, RULE, 2.0, None);
        }
        let hy = if story { top + 64.0 } else { top + 22.0 };
        let word = if best { "Best" } else { "Worst" };
        s.text(
            LABEL,
            hsize,
            x,
            hy,
            if best { ACCENT } else { TEXT },
            Anchor::Start,
            word,
        );
        let ch = csize * 1.75;
        let cy = hy - hsize * 0.36 - ch / 2.0;
        let mut cx = x + LABEL.width(hsize, word) + hsize * 1.2;
        cx += s.chip(cx, cy, csize, &format!("G{game_no} {}", clock(frame))) + csize * 0.4;
        if kill {
            s.chip(cx, cy, csize, "Kill");
        }
        // The two numbers, each under its key.
        let ky = hy + if story { 80.0 } else { 60.0 };
        let ny = ky + bsize * 0.92;
        let col = w / 2.0;
        let up = damage >= expected;
        let actual_fill = if up { ACCENT } else { TEXT2 };
        for (j, (key, v, fill)) in [
            ("Actual", damage, if up { ACCENT } else { TEXT }),
            ("Expected", expected, TEXT2),
        ]
        .into_iter()
        .enumerate()
        {
            let kx = x + j as f32 * col;
            // The key's swatch, as the tab's legend: the narrow accent bar, the wide grey one.
            let (sw, sh, sf) = if j == 0 {
                (ksize * 0.9, ksize * 0.18, actual_fill)
            } else {
                (ksize * 0.9, ksize * 0.55, CHART)
            };
            s.rect(kx, ky - ksize * 0.36 - sh / 2.0, sw, sh, sf);
            s.text(
                LABEL,
                ksize,
                kx + sw + ksize * 0.5,
                ky,
                MUTED,
                Anchor::Start,
                key,
            );
            let txt = pct(v / 100.0);
            let size = DISP.fit(bsize, &txt, col - 36.0);
            s.text(DISP, size, kx - size * 0.02, ny, fill, Anchor::Start, &txt);
        }
        // The bars, on one scale for both openings.
        let by = ny + if story { 48.0 } else { 32.0 };
        let span = |v: f32| (v.max(0.0) / max * w).max(2.0);
        s.rect(x, by, w, bar, BG);
        s.line(x, by + bar, x + w, by + bar, CHART, 2.0, None);
        s.rect(x, by, span(expected), bar, CHART);
        let inner = bar * 0.4;
        s.rect(
            x,
            by + (bar - inner) / 2.0,
            span(damage),
            inner,
            actual_fill,
        );
    }
    Some(bottom_credit(s, story))
}

/// Swings: the viewer's biggest gain and the opponent's, each as the viewer's change.
fn swings_panel(ctx: &ImageCtx, cards: &[&Card], s: &mut Svg, story: bool) -> Option<Credit> {
    let m = margin(story);
    let iw = s.w - 2.0 * m;
    let n = cards.len().max(1) as f32;
    let label_y = if story { 215.0 } else { 140.0 };
    s.text(
        LABEL,
        if story { 30.0 } else { 22.0 },
        m,
        label_y,
        MUTED,
        Anchor::Start,
        "Biggest swings",
    );
    for (i, c) in cards.iter().enumerate() {
        let Card::Swing {
            game_no,
            from_frame,
            to_frame,
            by_viewer,
            kind,
            delta,
        } = c
        else {
            continue;
        };
        let who = if *by_viewer {
            ctx.viewer
        } else {
            ctx.opponent()
        };
        let d = (delta * 100.0).round() as i64;
        let big = if *by_viewer {
            signed(d, "%")
        } else {
            signed(-d, "%")
        };
        let fill = if *by_viewer { ACCENT } else { TEXT };
        let kind = match kind {
            winprob::SwingKind::Hit => "Hit",
            winprob::SwingKind::Stock => "Stock",
        };
        let series = ctx.series_of(*game_no);
        // One block per swing: a row on the story, a column on the unfurl.
        let (x, top, w, sz) = if story {
            let h = (1290.0 - 250.0) / n;
            (m, 250.0 + i as f32 * h, iw, (30.0, 190.0, 30.0, 120.0))
        } else {
            let w = (iw - 60.0 * (n - 1.0)) / n;
            (
                m + i as f32 * (w + 60.0),
                205.0,
                w,
                (20.0, 136.0, 22.0, 96.0),
            )
        };
        let (lsize, bsize, csize, ch) = sz;
        if i > 0 {
            if story {
                s.line(m, top - 10.0, m + iw, top - 10.0, RULE, 2.0, None);
            } else {
                s.line(x - 30.0, top - 20.0, x - 30.0, 560.0, RULE, 2.0, None);
            }
        }
        let head = format!(
            "{} \u{b7} G{game_no} \u{b7} {}",
            ctx.name(who),
            clock(*from_frame)
        );
        let label_top = if story { top + 40.0 } else { top };
        s.text(
            LABEL,
            lsize,
            x,
            label_top,
            MUTED,
            Anchor::Start,
            &LABEL.clip(lsize, &head, w),
        );
        let by = label_top + bsize * 0.95;
        s.text(DISP, bsize, x - bsize * 0.02, by, fill, Anchor::Start, &big);
        let cy = by + csize * 1.1;
        let cx = x + s.chip(x, cy, csize, kind) + csize * 0.5;
        if let Some(series) = series {
            s.arrow_chip(
                cx,
                cy,
                csize,
                &pct(value_at(series, *from_frame)),
                &pct(value_at(series, *to_frame)),
            );
            let b = Box2 {
                x,
                y: cy + csize * 1.75 + csize * 1.2,
                w,
                h: ch,
                pad: 6.0,
            };
            s.polyline(
                &b.points(series, None),
                CHART,
                if story { 4.0 } else { 3.5 },
            );
            let part = b.points(series, Some((*from_frame, *to_frame)));
            if part.contains(' ') {
                s.polyline(
                    &part,
                    if *by_viewer { ACCENT } else { TEXT },
                    if story { 7.0 } else { 6.0 },
                );
            }
        }
    }
    Some(bottom_credit(s, story))
}

/// Games: one row per game (a column each on the unfurl), with its line when it has one.
fn games_panel(ctx: &ImageCtx, cards: &[&Card], s: &mut Svg, story: bool) -> Option<Credit> {
    let m = margin(story);
    let iw = s.w - 2.0 * m;
    let n = cards.len().max(1) as f32;
    let turning = ctx.turning();
    let any_series = cards
        .iter()
        .any(|g| matches!(g, Card::Game { series: Some(x), .. } if !x.is_empty()));
    s.text(
        LABEL,
        if story { 30.0 } else { 22.0 },
        m,
        if story { 215.0 } else { 150.0 },
        MUTED,
        Anchor::Start,
        "Games",
    );
    for (i, g) in cards.iter().enumerate() {
        let Card::Game {
            game_no,
            state,
            stage,
            stocks,
            damage,
            winner_side,
            series,
            ..
        } = g
        else {
            continue;
        };
        let head = format!("G{game_no} \u{b7} {}", game_result(state, *winner_side));
        let foot = format!(
            "{} stocks \u{b7} {}",
            pair(*stocks, |v| v.to_string()),
            pair(*damage, |d| format!("{}%", d.round() as i64)),
        );
        let series = series.as_deref().filter(|x| !x.is_empty());
        if story {
            let row_h = (1010.0 / n).min(if any_series { 300.0 } else { 180.0 });
            let t = 250.0 + i as f32 * row_h;
            s.line(m, t, m + iw, t, RULE, 2.0, None);
            let hsize = (row_h * 0.3).min(72.0);
            s.text(
                DISP,
                hsize,
                m,
                t + 24.0 + hsize * 0.8,
                TEXT,
                Anchor::Start,
                &head,
            );
            s.text(
                LABEL,
                26.0,
                m + iw,
                t + 24.0 + hsize * 0.8,
                MUTED,
                Anchor::End,
                &stage_short(*stage),
            );
            let fsize = 28.0;
            s.text(
                PLAIN,
                PLAIN.fit(fsize, &foot, iw),
                m,
                t + row_h - 26.0,
                TEXT2,
                Anchor::Start,
                &foot,
            );
            if let Some(series) = series {
                let y = t + 24.0 + hsize * 0.8 + 22.0;
                let h = t + row_h - 26.0 - fsize - 18.0 - y;
                if h > 20.0 {
                    let b = Box2 {
                        x: m,
                        y,
                        w: iw,
                        h,
                        pad: 4.0,
                    };
                    b.midline(s, 2.0, 8.0);
                    s.polyline(&b.points(series, None), TEXT, 4.0);
                    if let Some((tg, frame)) = turning {
                        if tg == *game_no {
                            s.circle(b.point(series, frame), 9.0, ACCENT);
                        }
                    }
                }
            }
        } else {
            let gap = 36.0;
            let w = (iw - gap * (n - 1.0)) / n;
            let x = m + i as f32 * (w + gap);
            s.line(x, 175.0, x + w, 175.0, RULE, 2.0, None);
            let hsize = DISP.fit(56.0, &head, w * 0.7);
            s.text(DISP, hsize, x, 240.0, TEXT, Anchor::Start, &head);
            s.text(
                LABEL,
                20.0,
                x + w,
                240.0,
                MUTED,
                Anchor::End,
                &stage_short(*stage),
            );
            if let Some(series) = series {
                let b = Box2 {
                    x,
                    y: 280.0,
                    w,
                    h: 200.0,
                    pad: 6.0,
                };
                b.midline(s, 2.0, 8.0);
                s.polyline(&b.points(series, None), TEXT, 4.0);
                if let Some((tg, frame)) = turning {
                    if tg == *game_no {
                        s.circle(b.point(series, frame), 9.0, ACCENT);
                    }
                }
            }
            let fy = if any_series { 530.0 } else { 290.0 };
            s.text(
                PLAIN,
                PLAIN.fit(22.0, &foot, w),
                x,
                fy,
                TEXT2,
                Anchor::Start,
                &foot,
            );
        }
    }
    any_series.then(|| bottom_credit(s, story))
}

/// Summary: the score, then rating, change, the low and the facts as a grid of numbers.
fn summary_panel(ctx: &ImageCtx, cards: &[&Card], s: &mut Svg, story: bool) -> Option<Credit> {
    let Some(Card::Summary {
        won,
        score: sc,
        rating_after,
        delta,
    }) = cards.first()
    else {
        return None;
    };
    let m = margin(story);
    let iw = s.w - 2.0 * m;
    let low = match ctx.result() {
        Some(Card::Result {
            set_series: Some(x),
            ..
        }) if !x.is_empty() => Some(x.iter().copied().fold(f32::INFINITY, f32::min)),
        _ => None,
    };
    let mut stats: Vec<(String, String, bool)> = vec![
        (
            "Rating".into(),
            (rating_after.round() as i64).to_string(),
            false,
        ),
        ("Change".into(), signed(delta.round() as i64, ""), true),
    ];
    if let Some(l) = low {
        stats.push(("Low".into(), pct(l), false));
    }
    for c in &cards[1..] {
        if let Card::Fact { label, value } = c {
            stats.push((fact_short(label).to_owned(), value.clone(), false));
        }
    }
    let head = format!(
        "{} \u{b7} vs {}",
        ctx.name(ctx.viewer),
        ctx.name(ctx.opponent())
    );
    let line = format!("{} {}", if *won { "W" } else { "L" }, score(*sc));
    if story {
        s.text(
            LABEL,
            30.0,
            m,
            215.0,
            MUTED,
            Anchor::Start,
            &LABEL.clip(30.0, &head, iw),
        );
        let big = DISP.fit(230.0, &line, iw);
        s.text(DISP, big, m - 4.0, 445.0, TEXT, Anchor::Start, &line);
        let cw = (iw - 30.0) / 2.0;
        for (i, (k, v, acc)) in stats.iter().enumerate() {
            let x = m + (i % 2) as f32 * (cw + 30.0);
            let t = 530.0 + (i / 2) as f32 * 205.0;
            s.line(x, t, x + cw, t, RULE, 2.0, None);
            s.text(
                LABEL,
                LABEL.fit(24.0, k, cw),
                x,
                t + 52.0,
                MUTED,
                Anchor::Start,
                k,
            );
            let size = DISP.fit(112.0, v, cw);
            s.text(
                DISP,
                size,
                x - 2.0,
                t + 168.0,
                if *acc { ACCENT } else { TEXT },
                Anchor::Start,
                v,
            );
        }
    } else {
        s.text(
            LABEL,
            22.0,
            m,
            150.0,
            MUTED,
            Anchor::Start,
            &LABEL.clip(22.0, &head, 480.0),
        );
        let big = DISP.fit(200.0, &line, 480.0);
        s.text(DISP, big, m - 4.0, 340.0, TEXT, Anchor::Start, &line);
        let x0 = 590.0;
        let cols = 3usize;
        let gap = 24.0;
        let cw = (s.w - m - x0 - gap * (cols as f32 - 1.0)) / cols as f32;
        for (i, (k, v, acc)) in stats.iter().enumerate() {
            let x = x0 + (i % cols) as f32 * (cw + gap);
            let t = 125.0 + (i / cols) as f32 * 190.0;
            s.line(x, t, x + cw, t, RULE, 2.0, None);
            s.text(
                LABEL,
                LABEL.fit(18.0, k, cw),
                x,
                t + 42.0,
                MUTED,
                Anchor::Start,
                k,
            );
            let size = DISP.fit(84.0, v, cw);
            s.text(
                DISP,
                size,
                x - 2.0,
                t + 135.0,
                if *acc { ACCENT } else { TEXT },
                Anchor::Start,
                v,
            );
        }
    }
    low.map(|_| bottom_credit(s, story))
}

#[cfg(test)]
mod tests {
    /// The five Signal faces load under their own family names and weights, and each style
    /// picks its face (a family that fails to match falls back to the text face silently).
    #[test]
    fn signal_faces_are_used() {
        let db = super::fontdb();
        let mut faces: Vec<(String, u16)> = db
            .faces()
            .map(|f| (f.families[0].0.clone(), f.weight.0))
            .collect();
        faces.sort();
        assert_eq!(
            faces,
            [
                ("Barlow Condensed".to_owned(), 700),
                ("Hasklig".to_owned(), 400),
                ("Hasklig".to_owned(), 500),
                ("Inter".to_owned(), 400),
                ("Inter".to_owned(), 600),
            ]
        );
        let (d, m, t) = (
            super::DISP.width(100.0, "WON"),
            super::LABEL.width(100.0, "WON"),
            super::PLAIN.width(100.0, "WON"),
        );
        assert!(
            d > 0.0 && m > 0.0 && t > 0.0,
            "display {d}, mono {m}, text {t}"
        );
        assert!(
            (d - t).abs() > 1.0 && (m - t).abs() > 1.0,
            "display {d}, mono {m}, text {t}"
        );
    }
}
