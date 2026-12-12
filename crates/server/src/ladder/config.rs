//! The `[ladder]` table.

use std::path::PathBuf;

use anyhow::bail;
use serde::Deserialize;

/// What to do with a game only one player's broadcast delivered.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum OneSided {
    /// Count it at once.
    Accept,
    /// Wait `one_sided_wait_secs` for the other stream, then count it (the default; how
    /// broadcast-tracked ladders usually treat a player whose broadcast dropped).
    #[default]
    Wait,
    /// Never count it; after the wait it is excluded and the players replay it.
    Reject,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct LadderConfig {
    /// The ladder site's public origin, for links in posts (e.g. `https://melee.rs`).
    #[serde(default = "default_site")]
    pub site: String,
    /// The ladder Slippi account's Spectator ID, shown to players (they broadcast to it).
    #[serde(default)]
    pub spectator_id: Option<String>,
    /// Games to win a set: best of `best_of`.
    #[serde(default = "default_best_of")]
    pub best_of: u8,
    /// Stage ids a game may be played on (Game Start stage ids).
    #[serde(default = "default_stages")]
    pub legal_stages: Vec<u16>,
    #[serde(default = "default_stocks")]
    pub stocks: u8,
    #[serde(default = "default_timer")]
    pub timer_secs: u32,
    /// Whether a game a player quit out of (LRAS) counts as that player's loss.
    #[serde(default = "default_true")]
    pub lras_is_loss: bool,
    #[serde(default)]
    pub one_sided: OneSided,
    #[serde(default = "default_one_sided_wait")]
    pub one_sided_wait_secs: i64,
    /// A set with no game seen this long after pairing is void (no-show).
    #[serde(default = "default_no_show")]
    pub no_show_secs: i64,
    /// An active set with no new game this long is void (abandoned).
    #[serde(default = "default_idle")]
    pub idle_secs: i64,
    /// An active ladder set whose two players have both not been seen (client poll or live push,
    /// queue page heartbeat, broadcast, upload) for this long is void: no rating change, no
    /// strike (queue.rs `tick`). 0: off.
    #[serde(default = "default_abandoned")]
    pub abandoned_set_secs: i64,
    /// An active ladder set where one player's game client has not been seen (polls and signed
    /// uploads only) for this long after a game ended, while the other's client polls, is
    /// forfeited by the one who is gone ("forfeit: left the set"; rated; owner Dec 11: 5
    /// minutes). With no game ended since its last poll it waits for the longest game too
    /// (`timer_secs` + 120 s); never while a game is pending or held; a website (stock Slippi)
    /// player is never forfeited by it. See queue.rs `left`. 0: off.
    #[serde(default = "default_left_set")]
    pub left_set_secs: i64,
    /// A new pairing waits this long for both players' clients to be seen again (the ready
    /// check) before it is dropped and both are re-queued.
    #[serde(default = "default_ready")]
    pub ready_secs: i64,
    /// Queue liveness (ladder/queue.rs): a queue entry whose player has not been seen for this
    /// long is never paired, not counted, and dropped. The game client polls every 3 s while
    /// queued (game repo: ladder_client.rs `POLL_QUEUED`), so the default is about three polls.
    #[serde(default = "default_queue_client_alive")]
    pub queue_client_alive_secs: i64,
    /// The same after the client's last poll said `busy=1` (in another online game): it does not
    /// poll during an online fight, which runs up to 8 minutes, so this covers one fight.
    #[serde(default = "default_queue_busy_alive")]
    pub queue_busy_alive_secs: i64,
    /// The same after the web queue page's last heartbeat (`POST /ladder/api/presence`, every
    /// 3 s while it is open). A browser runs a hidden tab's timers as rarely as once a minute,
    /// and a stock Slippi player's tab is hidden behind Dolphin, so this is about three minutes.
    #[serde(default = "default_queue_page_alive")]
    pub queue_page_alive_secs: i64,
    /// No broadcast, no pairing (ladder/queue.rs): a player who joined from the website's queue
    /// page (stock Slippi) is paired only while their broadcast to the Spectator ID is live.
    /// Players on our game client report directly and never wait.
    #[serde(default = "default_true")]
    pub require_broadcast_to_pair: bool,
    /// A queue entry waiting for its broadcast this long is dropped (no penalty).
    #[serde(default = "default_broadcast_wait")]
    pub broadcast_wait_secs: i64,
    /// How long a player who did not show (not broadcasting while the opponent was) may not
    /// queue: this for the first no-show, doubled for each further one within
    /// `no_show_memory_secs`, at most `no_show_cooldown_max_secs`.
    #[serde(default = "default_cooldown")]
    pub no_show_cooldown_secs: i64,
    #[serde(default = "default_cooldown_max")]
    pub no_show_cooldown_max_secs: i64,
    #[serde(default = "default_memory")]
    pub no_show_memory_secs: i64,
    /// Matchmaking: the rating window starts at `window_base` and widens by `window_per_sec`
    /// for every second waited, up to `window_max`.
    #[serde(default = "default_window_base")]
    pub window_base: f64,
    #[serde(default = "default_window_per_sec")]
    pub window_per_sec: f64,
    #[serde(default = "default_window_max")]
    pub window_max: f64,
    /// With exactly two players eligible to pair (alive, not away, not waiting for their
    /// broadcast) and both waiting at least this long, they are paired whatever their rating gap
    /// (owner Dec 11). With three or more the window rule holds. 0: off.
    #[serde(default = "default_solo_pair")]
    pub solo_pair_secs: i64,
    /// A rating is provisional until this many rated sets.
    #[serde(default = "default_provisional")]
    pub provisional_sets: i64,
    /// Glicko-2 rating period length; deviation grows per idle period.
    #[serde(default = "default_period_days")]
    pub period_days: f64,
    #[serde(default = "default_tau")]
    pub tau: f64,
    /// Only members of the Discord server (`[ladder.discord]`) may queue.
    #[serde(default = "default_true")]
    pub members_only: bool,
    /// Zitadel `sub`s let past `members_only` without Discord membership (owner's test logins).
    #[serde(default)]
    pub member_allow: Vec<String>,
    #[serde(default)]
    pub viewer: Option<ViewerSection>,
    #[serde(default)]
    pub discord: Option<DiscordSection>,
    /// A file holding the Discord webhook URL for result posts (kept out of the config, never
    /// logged). Absent: posts are stored but not sent.
    #[serde(default)]
    pub webhook_url_file: Option<PathBuf>,
    /// Where the webhook's URL must point (tests use a local one).
    #[serde(default = "default_webhook_prefix")]
    pub webhook_url_prefix: String,
    /// The game's direct report (`POST /ladder/api/games`, ladder/upload.rs): the largest
    /// replay accepted.
    #[serde(default = "default_upload_max_bytes")]
    pub upload_max_bytes: usize,
    /// The largest clip a clip worker may upload (`PUT /v1/clips/jobs/{job}`, `PUT /v1/clips/{moment}`,
    /// clips.rs): 1 MiB to 64 MiB, default 48 MiB (a 1080p highlight is about 35 MB).
    #[serde(default = "default_clip_max_bytes")]
    pub clip_max_bytes: usize,
    /// How far (seconds) an upload's signed time may be from ours, either way.
    #[serde(default = "default_upload_skew")]
    pub upload_skew_secs: i64,
    /// Signing keys an account may have registered at once (one per game install).
    #[serde(default = "default_max_client_keys")]
    pub max_client_keys: i64,
    /// Percent of uploaded games re-simulated by the verifier at random (disputed uploaded
    /// games always are).
    #[serde(default = "default_verify_sample_pct")]
    pub verify_sample_pct: u8,
    /// A lone upload (nothing from the opponent's side) counts this long after it arrived
    /// unless the opponent disputes it first; their confirm counts it at once.
    #[serde(default = "default_lone_upload")]
    pub lone_upload_secs: i64,
    /// The key of bracket set procedures' draws (the coin, random stages, timeout moves:
    /// HMAC-SHA256, ladder/procedure.rs). At least 32 characters; never in `Debug`. Absent:
    /// bracket sets are played without a procedure, as before.
    #[serde(default)]
    pub procedure_secret: Option<ProcedureSecret>,
    /// A ladder set's stage pick (ladder/procedure.rs `random_then_loser_picks`): seconds the
    /// loser of a game has to pick the next stage before the site picks one at random.
    #[serde(default = "default_pick")]
    pub pick_secs: u16,
}

/// [`LadderConfig::procedure_secret`]: shown as `<redacted>` in `Debug`.
#[derive(Deserialize, Clone, PartialEq, Eq)]
#[serde(transparent)]
pub struct ProcedureSecret(pub String);

impl std::fmt::Debug for ProcedureSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Shortest accepted `ladder.procedure_secret`.
pub const MIN_PROCEDURE_SECRET_CHARS: usize = 32;

/// Where the ladder's live games come from.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ViewerSource {
    /// Our game's headless viewer (`melee slippi-viewer --notify ...`), on the same machine:
    /// it writes `out_dir/<broadcastId>/Game_*.slp` and POSTs each event to the server's
    /// loopback notify listener (`notify_listen`). No Windows PC or Slippi Launcher.
    #[default]
    SlippiViewer,
    /// A Slippi Launcher's Spectate Remote Control (`url`, `spectate_dir`): the test kit's
    /// fallback.
    Launcher,
}

/// `[ladder.viewer]`: where games come from (`source`), and its settings.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct ViewerSection {
    #[serde(default)]
    pub source: ViewerSource,
    /// `slippi-viewer`: the viewer's `--out-dir` (required). Only `.slp` files inside it are
    /// read.
    #[serde(default)]
    pub out_dir: Option<PathBuf>,
    /// `slippi-viewer`: the address the notify listener binds, a loopback IP and port
    /// (`127.0.0.1:8791` by default). The viewer's `--notify` is
    /// `http://<notify_listen>/ladder/internal/slp`.
    #[serde(default = "default_notify_listen")]
    pub notify_listen: String,
    /// `launcher`: `ws://127.0.0.1:49809` by default (loopback only).
    #[serde(default = "default_viewer_url")]
    pub url: String,
    /// The Launcher's spectate folder; absent: learned from the Launcher.
    #[serde(default)]
    pub spectate_dir: Option<PathBuf>,
    #[serde(default = "default_max_watching")]
    pub max_watching: usize,
    /// Watch one broadcast per active set: the players' two broadcasts of a game, watched at
    /// once, clash in one file (the Launcher names files by start second). Off: watch
    /// everything offered (only for tools and tests).
    #[serde(default = "default_true")]
    pub one_per_set: bool,
    /// With both players broadcasting, switch the watched stream to the other player after
    /// every game, so both players' streams carry the set.
    #[serde(default = "default_true")]
    pub alternate: bool,
    /// How often the broadcast list is refreshed (and the watched stream switched).
    #[serde(default = "default_list_ms")]
    pub list_interval_ms: u64,
}

/// `[ladder.discord]`: membership from the ladder's Discord server via our bot.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct DiscordSection {
    pub guild_id: String,
    /// A file holding the bot token (never in the config, never logged). The bot needs the
    /// Server Members privileged intent to list members.
    pub bot_token_file: PathBuf,
    /// Only members with this role count (absent: every member).
    #[serde(default)]
    pub member_role: Option<String>,
    #[serde(default = "default_sync_secs")]
    pub sync_secs: u64,
    #[serde(default = "default_discord_api")]
    pub api_base: String,
}

fn default_site() -> String {
    "https://melee.rs".into()
}
fn default_best_of() -> u8 {
    3
}
/// Fountain of Dreams, Pokémon Stadium, Yoshi's Story, Dream Land, Battlefield, Final
/// Destination.
fn default_stages() -> Vec<u16> {
    vec![2, 3, 8, 28, 31, 32]
}
fn default_stocks() -> u8 {
    4
}
fn default_timer() -> u32 {
    480
}
fn default_upload_max_bytes() -> usize {
    16 << 20
}
fn default_clip_max_bytes() -> usize {
    48 << 20
}
fn default_upload_skew() -> i64 {
    300
}
fn default_max_client_keys() -> i64 {
    10
}
fn default_verify_sample_pct() -> u8 {
    10
}
fn default_lone_upload() -> i64 {
    86_400
}
fn default_true() -> bool {
    true
}
fn default_one_sided_wait() -> i64 {
    300
}
fn default_no_show() -> i64 {
    600
}
fn default_idle() -> i64 {
    1200
}
fn default_pick() -> u16 {
    30
}
fn default_abandoned() -> i64 {
    600
}
fn default_left_set() -> i64 {
    300
}
fn default_solo_pair() -> i64 {
    10
}
fn default_ready() -> i64 {
    180
}
fn default_queue_client_alive() -> i64 {
    10
}
fn default_queue_busy_alive() -> i64 {
    600
}
fn default_queue_page_alive() -> i64 {
    180
}
fn default_broadcast_wait() -> i64 {
    600
}
fn default_cooldown() -> i64 {
    900
}
fn default_cooldown_max() -> i64 {
    7 * 86_400
}
fn default_memory() -> i64 {
    30 * 86_400
}
fn default_window_base() -> f64 {
    100.0
}
fn default_window_per_sec() -> f64 {
    5.0
}
fn default_window_max() -> f64 {
    700.0
}
fn default_provisional() -> i64 {
    10
}
fn default_period_days() -> f64 {
    7.0
}
fn default_tau() -> f64 {
    0.5
}
fn default_webhook_prefix() -> String {
    "https://discord.com/api/webhooks/".into()
}
fn default_viewer_url() -> String {
    "ws://127.0.0.1:49809".into()
}
fn default_notify_listen() -> String {
    "127.0.0.1:8791".into()
}
fn default_max_watching() -> usize {
    16
}
fn default_list_ms() -> u64 {
    3000
}
fn default_sync_secs() -> u64 {
    600
}
fn default_discord_api() -> String {
    "https://discord.com/api/v10".into()
}

impl Default for LadderConfig {
    fn default() -> Self {
        toml::from_str("").expect("every ladder field has a default")
    }
}

impl Default for ViewerSection {
    fn default() -> Self {
        toml::from_str("").expect("every viewer field has a default")
    }
}

impl ViewerSection {
    /// `notify_listen` as a loopback socket address.
    pub fn notify_addr(&self) -> anyhow::Result<std::net::SocketAddr> {
        let addr: std::net::SocketAddr = self
            .notify_listen
            .parse()
            .map_err(|_| anyhow::anyhow!("ladder.viewer.notify_listen must be IP:port"))?;
        if !addr.ip().is_loopback() {
            bail!("ladder.viewer.notify_listen must be a loopback address");
        }
        Ok(addr)
    }
}

impl LadderConfig {
    pub fn wins_needed(&self) -> i64 {
        i64::from(self.best_of / 2 + 1)
    }

    pub fn glicko(&self) -> bracket::glicko::Params {
        bracket::glicko::Params {
            tau: self.tau,
            ..Default::default()
        }
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        if self.verify_sample_pct > 100 {
            bail!("ladder.verify_sample_pct must be 0 to 100");
        }
        if let Some(secret) = &self.procedure_secret {
            if secret.0.chars().count() < MIN_PROCEDURE_SECRET_CHARS {
                bail!("ladder.procedure_secret must be at least {MIN_PROCEDURE_SECRET_CHARS} characters");
            }
        }
        if self.abandoned_set_secs < 0 || self.left_set_secs < 0 || self.solo_pair_secs < 0 {
            bail!("ladder.abandoned_set_secs, left_set_secs and solo_pair_secs must be 0 (off) or more");
        }
        if self.upload_skew_secs < 30 || self.upload_max_bytes < 1024 || self.max_client_keys < 1 {
            bail!("ladder.upload_skew_secs must be at least 30, upload_max_bytes 1024, max_client_keys 1");
        }
        if !(1 << 20..=crate::clips::UPLOAD_BODY_CAP).contains(&self.clip_max_bytes) {
            bail!("ladder.clip_max_bytes must be 1 MiB to 64 MiB");
        }
        if self.best_of == 0 || self.best_of % 2 == 0 || self.best_of > 9 {
            bail!("ladder.best_of must be odd, 1 to 9");
        }
        if self.legal_stages.is_empty() {
            bail!("ladder.legal_stages must not be empty");
        }
        if !(1..=99).contains(&self.stocks) {
            bail!("ladder.stocks must be 1 to 99");
        }
        if self.window_base < 0.0 || self.window_per_sec < 0.0 || self.window_max < self.window_base {
            bail!("ladder.window_*: base and per_sec must be >= 0 and max >= base");
        }
        if self.period_days <= 0.0 || !(0.1..=2.0).contains(&self.tau) {
            bail!("ladder.period_days must be > 0 and ladder.tau 0.1 to 2");
        }
        for v in [self.one_sided_wait_secs, self.no_show_secs, self.idle_secs, self.no_show_cooldown_secs] {
            if v < 0 {
                bail!("ladder.*_secs must not be negative");
            }
        }
        if self.pick_secs == 0 {
            bail!("ladder.pick_secs must be > 0");
        }
        if self.ready_secs <= 0 {
            bail!("ladder.ready_secs must be > 0");
        }
        if self.queue_client_alive_secs <= 0 || self.queue_busy_alive_secs <= 0 || self.queue_page_alive_secs <= 0 {
            bail!("ladder.queue_*_alive_secs must be > 0");
        }
        if self.broadcast_wait_secs <= 0 {
            bail!("ladder.broadcast_wait_secs must be > 0");
        }
        if let Some(v) = &self.viewer {
            match v.source {
                ViewerSource::SlippiViewer => {
                    if v.out_dir.is_none() {
                        bail!("ladder.viewer.out_dir is required with source = \"slippi-viewer\" (the default; source = \"launcher\" for Spectate Remote Control)");
                    }
                    v.notify_addr()?;
                }
                ViewerSource::Launcher => {
                    ladder_viewer::check_url(&v.url).map_err(|e| anyhow::anyhow!("ladder.viewer.url: {e}"))?;
                    if v.max_watching == 0 {
                        bail!("ladder.viewer.max_watching must be at least 1");
                    }
                }
            }
        }
        if let Some(d) = &self.discord {
            if d.guild_id.is_empty() || !d.guild_id.bytes().all(|b| b.is_ascii_digit()) {
                bail!("ladder.discord.guild_id must be a Discord id (digits)");
            }
        }
        if self.members_only && self.discord.is_none() {
            bail!("ladder.members_only needs [ladder.discord] (or set members_only = false)");
        }
        Ok(())
    }
}
