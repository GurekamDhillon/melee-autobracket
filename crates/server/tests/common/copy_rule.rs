//! The copy rule: every page carries labels and numbers, no sentences. Shared by the page
//! tests (`ladder.rs`) and the recap head tests (`recaps.rs`).
#![allow(dead_code)]

/// The strings of three or more words a page may show: the owner's approved strings, and
/// labels that are names (a character, a stage, a round) rather than copy.
pub const LABELS: &[&str] = &[
    // download page (owner approved Dec 11)
    "NTSC 1.02 disc image",
    "Windows or Linux, 64-bit",
    "Checksums and older builds",
    "No build yet",
    "Code on GitHub",
    "v on GitHub",
    // ladder queue page: the broadcast wait (owner approved Dec 11)
    "Waiting for your broadcast",
    "Start a broadcast in Slippi Launcher to this Spectator ID. Open Dolphin first.",
    // approved by the owner
    "Moonwalk",
    "Data from Lunar Melee (lunarmelee.com)",
    "Character renders and stock icons: Melee CSProject",
    // the melee:// twin page's button (owner's task brief, Dec 4)
    "Open in game",
    // the site-models plan's recap tab labels (Task 16 brief, verbatim)
    "Time in danger",
    "Out of shield",
    // the account page's recap toggle (owner OK 2026-12-05)
    "Show my set recaps publicly",
    // Moonwalk's upload notice and its box (owner, Dec 12, approved verbatim)
    "Your replays are saved to melee.rs to improve rankings and highlights for everyone. Names and connect codes are removed first.",
    "Analyse only, don't upload",
    // the account page's "Save my replays" row and its line (owner, Dec 12 answers, verbatim)
    "Save my replays",
    "Saved replays improve rankings and highlights. Names and connect codes are removed first.",
    // account privacy settings (owner, Dec 11 spec table)
    "Featured on site",
    "Clips by opponents",
    "Live on stream",
    // the player page's trading card (labels; owner OK 2026-12-05)
    "Card",
    "Flip",
    "Best matchup",
    // the trading card's medal: its label, before the ordinal and the event (owner OK 2026-12-05)
    "Best finish",
    // the players binder and the schedule (labels; owner OK 2026-12-05)
    "Main",
    "Sort",
    "Recent",
    "Live now",
    "This week",
    "Past events",
    "Today",
    "Enter ▸",
    "Start",
    "Days",
    "Hours",
    "Min",
    "Sec",
    "History ▸",
    "Starts in",
    // the schedule's calendar toggle, its status chip and the posters' label (owner OK 2026-12-05)
    "Week",
    "Month",
    "View",
    "Sign-ups",
    "Champion",
    // the event page's podium medal label and its section heads (owner OK 2026-12-05)
    "Place",
    "Entrants",
    "Bracket",
    // the event page's website sign-up, replacing the client's commands (owner OK 2026-12-05)
    "Sign up ▸",
    "Sign in ▸",
    "Signed up",
    "No player",
    "Closed",
    "Full",
    // the event page's withdraw, two clicks (owner OK 2026-12-05)
    "Withdraw ▸",
    "Confirm withdraw ▸",
    // the landing's match day and poster: section heads and doors (owner OK 2026-12-05)
    "Top of the ladder",
    "Join queue",
    "Sets today",
    "Grand final",
    "Single elim",
    "Double elim",
    "Format",
    "Movers",
    "Latest",
    "Schedule ▸",
    "Results ▸",
    "Sign up",
    // the ladder's rankings column (owner OK 2026-12-05)
    "Last 5",
    // the pack overlay's prompt (owner OK 2026-12-05)
    "Open pack ▸",
    // the packs page and its wrappers (pending owner OK)
    "Packs",
    "Event pack",
    "Season pack",
    "Collection pack",
    "Open ▸",
    "Skip ▸",
    "Cards",
    "Binder ▸",
    "Close",
    "Week",
    "EVENT PACK",
    "SEASON PACK",
    "COLLECTION PACK",
    // the players binder's own collection (pending owner OK)
    "Mine",
    "Season",
    // the set page's procedure panel (scratch/bracket-strikes-plan.md S7): labels, and the plan's
    // drafted wording, approved by the owner Dec 7 ("Ok to all"): these, "Coin toss: <name>
    // strikes first", "<name> is striking / banning / picking", and the panel's and the admin
    // Review panel's buttons and chips (Your turn · Strike / Ban / Pick, Accept, Decline,
    // Offered · <stage>, Waive clause, Stage clause, Paused, Review, Won here, Organiser, You,
    // Undo, +30s, Pause, Resume, First · <name>, Set stage, Restart game, Ladder set, Step)
    "Set procedure",
    "Keep this game",
    "Hidden until both pick",
    "Play on Slippi: Direct, code",
    "When Slippi asks for the stage, pick",
    "Coin toss: you strike first",
    "Time's up: random strike",
    "Time's up: random ban",
    "Time's up: random pick",
    "Changed by organiser",
    "Paused by organiser",
    "Offer this stage",
    // the binder's move cards: their section and rarities (move-cards design, part 4; pending owner OK)
    "Moves",
    "Common",
    "Rare",
    "Ultra",
    "Secret",
    // the recap's way back to its set (owner OK 2026-12-08)
    "Set ▸",
    // the packs page's empty state (owner OK 2026-12-08)
    "No packs to open ▸ Your cards",
    // the 404 page, account menu, live view and Moonwalk bar (owner OK 2026-12-08)
    "Not found",
    "Home ▸",
    "Admin",
    "Event ▸",
    "Watch ▸",
    "melee.rs ▸",
    // the footer's legal links (owner OK 2026-12-08)
    "Privacy",
    "Terms",
    // admin live sets (Dec 11)
    "Put on stream",
    // names
    "Mr. Game & Watch",
    "Fountain of Dreams",
    "Princess Peach's Castle",
    "Mushroom Kingdom I",
    "Mushroom Kingdom II",
    "Grand final reset",
    "Head to head",
];

/// Placeholder strings awaiting the owner's OK: (string, where it appears). Accepted like
/// [`LABELS`] until then.
pub const PENDING: &[(&str, &str)] = &[
    // DRAFT label: the account page's packs setting (coordinator, Dec 11; owner's OK pending)
    ("Cards in others' packs", "account page: the card_in_packs switch"),
];

/// The words of `s`: whitespace-separated tokens that start with a letter and hold only
/// letters, an apostrophe or an inner hyphen (`Sign-ups`), once quotes and brackets around them
/// and a sentence's closing punctuation are trimmed. One letter is a word ("Watch a set").
/// Separators (`·`, `–`, `→`, `▸`), numbers, codes, selectors (`.nav`), flags (`--tag`) and
/// URLs are not words.
pub fn words(s: &str) -> Vec<&str> {
    s.split_whitespace()
        .map(|w| w.trim_start_matches(|c: char| "(\"“‘".contains(c)))
        .map(|w| w.trim_end_matches(|c: char| ".,:;!?)\"”’…".contains(c)))
        .filter(|w| {
            w.chars().next().is_some_and(char::is_alphabetic)
                && !w.ends_with('-')
                && w.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '’' || c == '-')
        })
        .collect()
}

/// Whether `s` reads as copy rather than a label: three or more words that are not on the
/// [`LABELS`] list, or two or more that end like a sentence (`.`, `!`, `?`, not an ellipsis).
/// A command line (it has a `--flag`) is code, not copy.
pub fn sentence_like(s: &str) -> bool {
    let s = s.trim();
    if LABELS.contains(&s)
        || PENDING.iter().any(|(p, _)| *p == s)
        || s.split_whitespace().any(|t| t.starts_with("--") && t.len() > 2)
    {
        return false;
    }
    let w = words(s);
    let ends = (s.ends_with('.') && !s.ends_with("..")) || s.ends_with('!') || s.ends_with('?');
    w.len() >= 3 || (ends && w.len() >= 2)
}

/// The class names a page's stylesheet defines (`.ld-box`, `.n`), so a script's class list
/// ("ld-box ld-below ld-full", "n q wide") is not read as words.
pub fn class_names(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for css in html.split("<style>").skip(1).filter_map(|s| s.split("</style>").next()) {
        let cs: Vec<char> = css.chars().collect();
        for i in 0..cs.len() {
            if cs[i] != '.' || i + 1 >= cs.len() || !(cs[i + 1].is_alphabetic() || cs[i + 1] == '-') {
                continue;
            }
            // `1.5em` is a number; `td.n` and `.a.b` are classes.
            if i > 0 && cs[i - 1].is_ascii_digit() {
                continue;
            }
            let name: String =
                cs[i + 1..].iter().take_while(|c| c.is_alphanumeric() || **c == '-' || **c == '_').collect();
            out.push(name);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Whether every token of `s` is one of the page's class names: a class list, not text.
fn is_class_list(s: &str, classes: &[String]) -> bool {
    let mut tokens = s.split_whitespace().peekable();
    tokens.peek().is_some() && tokens.all(|t| classes.binary_search(&t.to_owned()).is_ok())
}

/// The text a page shows from its HTML: text between tags, and the `aria-label`,
/// `placeholder`, `title`, `alt`, `value` and `content` attributes. Scripts and styles are
/// skipped.
pub fn html_text(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    for skip in ["<script", "<style"] {
        while let Some(i) = rest.find(skip) {
            let end = rest[i..].find(&format!("</{}>", &skip[1..])).map_or(rest.len(), |j| i + j);
            out.extend(html_text(&rest[..i]));
            rest = &rest[end..];
        }
    }
    let mut text = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in rest.chars() {
        match c {
            '<' => {
                in_tag = true;
                if !text.trim().is_empty() {
                    out.push(text.trim().to_owned());
                }
                text.clear();
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                for attr in ["aria-label", "placeholder", "title", "alt", "value", "content"] {
                    for at in tag.match_indices(&format!(" {attr}=\"")).map(|(i, m)| i + m.len()) {
                        let v = &tag[at..];
                        out.push(v[..v.find('"').unwrap_or(v.len())].to_owned());
                    }
                }
            }
            _ if in_tag => tag.push(c),
            _ => text.push(c),
        }
    }
    out
}

/// A script's string literals in order, each with its byte span, comments skipped.
pub fn js_literals(js: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let cs: Vec<(usize, char)> = js.char_indices().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i].1;
        let next = cs.get(i + 1).map(|x| x.1);
        if c == '/' && next == Some('/') {
            while i < cs.len() && cs[i].1 != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            i += 2;
            while i + 1 < cs.len() && !(cs[i].1 == '*' && cs[i + 1].1 == '/') {
                i += 1;
            }
            i += 2;
        } else if c == '"' || c == '\'' || c == '`' {
            let start = cs[i].0;
            let mut lit = String::new();
            i += 1;
            while i < cs.len() && cs[i].1 != c {
                if cs[i].1 == '\\' {
                    i += 1;
                }
                if i < cs.len() {
                    lit.push(cs[i].1);
                }
                i += 1;
            }
            let end = cs.get(i).map_or(js.len(), |x| x.0 + 1);
            out.push((start, end, lit));
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

/// The string literals of a script, comments skipped.
pub fn js_strings(js: &str) -> Vec<String> {
    js_literals(js).into_iter().map(|(_, _, s)| s).collect()
}

/// A literal that can only be the middle of a sentence: words with a space on both sides
/// (`" beat "`, `" lost to "`), to be put between two values.
fn connective(s: &str) -> bool {
    s.len() > 2 && s.starts_with(' ') && s.ends_with(' ') && !words(s).is_empty()
}

/// Whether the ternary whose `?` is at byte `q` and whose last branch ends at byte `end` is put
/// between two values: it sits in brackets with a `+` before them and a `+` after
/// (`a + " " + (won ? "beat" : "lost to") + " " + b`), however the ternary itself is spaced.
fn between_values(js: &str, q: usize, end: usize) -> bool {
    let after = js[end..].trim_start_matches(|c: char| c.is_whitespace() || c == ')');
    if !after.starts_with('+') {
        return false;
    }
    let mut depth = 0usize;
    for (i, c) in js[..q].char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' if depth == 0 => return js[..i].trim_end().ends_with('+'),
            '(' => depth -= 1,
            ';' | '{' | '}' | ',' if depth == 0 => return false,
            _ => {}
        }
    }
    false
}

/// Text a script builds out of pieces:
/// - each run of literals joined by `+` (`"Game " + n + " is over"` reads "Game  is over";
///   the values between add no words);
/// - every `.join` whose separator holds a letter (`.join(" and ")`) or that joins an array
///   literal with a space (`[…].join(" ")`); a join of computed values with a space (SVG
///   points) is not text;
/// - every ternary choosing between connectives (`won ? " beat " : " lost to "`), or between
///   words put between two values (`a + " " + (won?"beat":"lost to") + " " + b`), shown as
///   `" beat " : " lost to "`.
pub fn js_built(js: &str) -> Vec<String> {
    let lits = js_literals(js);
    let mut out = Vec::new();
    let mut i = 0;
    while i < lits.len() {
        let mut text = lits[i].2.clone();
        let mut j = i;
        while j + 1 < lits.len() {
            let between = js[lits[j].1..lits[j + 1].0].trim();
            let joined = between.starts_with('+')
                && between.ends_with('+')
                && between.len() < 120
                && !between.contains([';', '{', '}', ',']);
            if !joined {
                break;
            }
            text.push_str(&lits[j + 1].2);
            j += 1;
        }
        if j > i {
            out.push(text);
        }
        i = j + 1;
    }
    for w in lits.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let cond = js[..a.0].trim_end();
        let ternary = js[a.1..b.0].trim() == ":" && cond.ends_with('?');
        let worded = !words(&a.2).is_empty() || !words(&b.2).is_empty();
        let middle = ternary && worded && between_values(js, cond.len() - 1, b.1);
        if ternary && (connective(&a.2) || connective(&b.2) || middle) {
            out.push(format!("{:?} : {:?}", a.2, b.2));
        }
    }
    for (start, _, sep) in &lits {
        if !js[..*start].ends_with(".join(") {
            continue;
        }
        let before = js[..*start - ".join(".len()].trim_end();
        if sep.chars().any(char::is_alphabetic) || (sep == " " && before.ends_with(']')) {
            out.push(format!(".join({sep:?})"));
        }
    }
    out
}

/// The copy of a served page: its HTML text, its whole script's literals (site.js included)
/// that read as sentences (class lists of the page's own stylesheet aside), and any text the
/// script builds from pieces.
pub fn prose_in(page: &str) -> Vec<String> {
    let page = without_legal_text(page);
    let page = page.as_str();
    let classes = class_names(page);
    let script = page.split("<script>").nth(1).and_then(|s| s.split("</script>").next()).unwrap_or("");
    // A vendored library's own strings (its errors, its defaults) are not the page's copy.
    let unvendored;
    let script = match (script.find("/*! vendor: "), script.find("/*! end vendor */")) {
        (Some(a), Some(b)) if a < b => {
            unvendored = format!("{}{}", &script[..a], &script[b..]);
            unvendored.as_str()
        }
        _ => script,
    };
    let mut texts = html_text(page);
    texts.extend(js_strings(script).into_iter().filter(|t| !is_class_list(t, &classes)));
    let mut out: Vec<String> = texts.into_iter().filter(|t| sentence_like(t)).collect();
    out.extend(
        js_built(script)
            .into_iter()
            .filter(|t| t.starts_with(".join(") || t.contains("\" : \"") || sentence_like(t)),
    );
    out
}

/// The titles a page's `<head>` carries for a browser tab or a link unfurl: `<title>` and the
/// `content` of `og:title`, `og:site_name` and `twitter:title`, unescaped enough to compare.
pub fn head_titles(page: &str) -> Vec<String> {
    let head = page.split("</head>").next().unwrap_or("");
    let unescape = |s: &str| {
        s.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&#39;", "'").replace("&amp;", "&")
    };
    let mut out = Vec::new();
    if let Some(t) = head.split("<title>").nth(1).and_then(|s| s.split("</title>").next()) {
        out.push(unescape(t));
    }
    for key in ["og:title", "og:site_name", "twitter:title"] {
        for tag in head.split("<meta").skip(1) {
            let tag = tag.split('>').next().unwrap_or("");
            if !tag.contains(&format!("\"{key}\"")) {
                continue;
            }
            if let Some(v) = tag.split("content=\"").nth(1).and_then(|s| s.split('"').next()) {
                out.push(unescape(v));
            }
        }
    }
    out
}

/// The words a head title adds besides the `names` it shows (players' names are data, not
/// copy): a title is names, numbers and separators, so this is empty for a label.
pub fn title_words(title: &str, names: &[&str]) -> Vec<String> {
    let mut rest = title.to_owned();
    let mut names = names.to_vec();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    for n in names {
        rest = rest.replace(n, " ");
    }
    words(&rest).into_iter().map(str::to_owned).collect()
}

/// `page` without the Privacy or Terms page's rendered text (its `<article class="ld-panel
/// legal">`): that prose is the owner's own, approved Dec 8, 2026. Only those two pages, and only
/// that article; the rest of them (the shell, the title row, the script) is still checked.
fn without_legal_text(page: &str) -> String {
    const OPEN: &str = r#"<article class="ld-panel legal">"#;
    let legal = [r#"<body data-page="privacy">"#, r#"<body data-page="terms">"#];
    match (legal.iter().any(|b| page.contains(b)), page.find(OPEN)) {
        (true, Some(start)) => {
            let end = page[start..].find("</article>").map_or(page.len(), |e| start + e);
            format!("{}{}", &page[..start], &page[end..])
        }
        _ => page.to_owned(),
    }
}
