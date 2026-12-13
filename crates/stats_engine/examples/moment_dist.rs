//! Builds the moments ranking table from a folder of replays (local, read-only):
//! `moment_dist <dir> [games=200] > moments_cdf.json`. Runs `moments::find` over up to `games`
//! evenly sampled `.slp` files and prints, per kind, 101 quantile points of `raw` (the table
//! `moments::Cdf` loads). Optional site models: `MOMENTS_DANGER`, `MOMENTS_PUNISH` (weight
//! files). No win% series here, so comebacks rank by stock deficit. Never ship the sample.

use std::collections::BTreeMap;

use stats_engine::moments::{find, Cdf, GameInfo, Kind};
use stats_engine::Models;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: moment_dist <dir> [games=200]");
    let want: usize = args.next().map_or(200, |n| n.parse().expect("games"));
    let mut models = Models::default();
    for (kind, var) in [("danger", "MOMENTS_DANGER"), ("punish", "MOMENTS_PUNISH")] {
        if let Ok(path) = std::env::var(var) {
            let id = models.set(kind, &std::fs::read(&path).expect("model file")).expect("model");
            eprintln!("{kind}: {id}");
        }
    }
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "slp"))
        .collect();
    files.sort();
    let step = (files.len() / want.max(1)).max(1);
    let mut samples: BTreeMap<Kind, Vec<f32>> = BTreeMap::new();
    let mut games = 0;
    for path in files.iter().step_by(step).take(want) {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let (Ok(facts), Ok(frames)) = (replay::parse(&bytes), replay::frames(&bytes)) else { continue };
        let info = GameInfo {
            start_stocks: facts.players.first().map_or(4, |p| p.start_stocks),
            winner_port: replay::winner_port(&facts),
        };
        games += 1;
        for m in find(&frames, &models, None, &info) {
            samples.entry(m.kind).or_default().push(m.raw);
        }
    }
    let mut cdf = Cdf::build(&samples, 101);
    // The server refuses a table missing a kind or thin in one (Cdf::from_json); say which.
    for k in Kind::ALL {
        let n = cdf.kinds.get(k.key()).map_or(0, Vec::len);
        if n < stats_engine::moments::MIN_POINTS {
            eprintln!("warning: {} has {n} points (needs {}): the server will refuse this table", k.key(), stats_engine::moments::MIN_POINTS);
        }
    }
    cdf.version = format!("moments-{games}g");
    for (k, v) in &samples {
        eprintln!("{:<14} {}", k.key(), v.len());
    }
    println!("{}", cdf.to_json());
}
