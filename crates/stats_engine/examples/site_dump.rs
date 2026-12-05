//! Dumps conversions and habit counts for a list of replays, one JSON line per game.
//! Reads `[{"gid": .., "path": ".."}]` on stdin; writes
//! `{"gid","ok","err"?,"ports":[lo,hi],"conversions":[..],"habits":[..,..]}` per game.
//! `--check-pop <path>` parses a habit population table instead and prints a summary.
//! Run: `cargo run --release -p stats_engine --example site_dump < list.json`.

use serde_json::{json, Value};
use stats_engine::{conversions, habits, Conversion, OpeningType};
use std::io::{Read, Write};

fn conv_json(c: &Conversion) -> Value {
    let opening = match c.opening {
        OpeningType::NeutralWin => "neutral-win",
        OpeningType::CounterAttack => "counter-attack",
        OpeningType::Trade => "trade",
    };
    json!({
        "attacker": c.attacker,
        "victim": c.victim,
        "start_frame": c.start_frame,
        "end_frame": c.end_frame,
        "start_percent": c.start_percent,
        "end_percent": c.end_percent,
        "did_kill": c.did_kill,
        "moves": c.moves,
        "opening": opening,
    })
}

fn dump(path: &str) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read: {e}"))?;
    let frames = replay::frames(&bytes).map_err(|e| e.to_string())?;
    let first = frames.first().ok_or_else(|| "no frames".to_string())?;
    let convs: Vec<Value> = conversions(&frames).iter().map(conv_json).collect();
    let h = habits(&frames);
    Ok(json!({
        "ok": true,
        "ports": [first.p[0].port, first.p[1].port],
        "conversions": convs,
        "habits": h,
    }))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--check-pop") {
        let path = args.get(i + 1).expect("--check-pop <path>");
        let bytes = std::fs::read(path).expect("read pop table");
        match habits::PopTable::from_json(&bytes) {
            Ok(t) => println!("ok version={} min_n={} bands={:?} cells={} bytes={}", t.version, t.min_n, t.bands, t.cells.len(), bytes.len()),
            Err(e) => {
                eprintln!("bad pop table: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).expect("stdin");
    let list: Vec<Value> = serde_json::from_str(&input).expect("stdin is a JSON list");
    let out = std::io::stdout();
    let mut out = std::io::BufWriter::new(out.lock());
    for item in list {
        let gid = item["gid"].clone();
        let path = item["path"].as_str().unwrap_or("");
        let mut line = match dump(path) {
            Ok(v) => v,
            Err(e) => json!({"ok": false, "err": e, "ports": [], "conversions": [], "habits": []}),
        };
        line["gid"] = gid;
        writeln!(out, "{line}").expect("stdout");
    }
}
