//! Score distribution of the highlight picker over a folder of replays (local, read-only):
//! `hl_score_dist <dir> [games=200]`. Prints percentiles of every punish's score and how many
//! pass each candidate floor. Stored win% swings are not available here (swing = 0).

use autobracket_server::highlights::pick::{candidate, punishes, GameSwings};

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("dir");
    let want: usize = args.next().map_or(200, |n| n.parse().unwrap());
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "slp"))
        .collect();
    files.sort();
    let step = (files.len() / want).max(1);
    let (mut games, mut all, mut kills) = (0, Vec::new(), 0usize);
    for path in files.iter().step_by(step).take(want) {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let Ok(frames) = replay::frames(&bytes) else { continue };
        let Some(first) = frames.first() else { continue };
        let g = GameSwings {
            game_id: 0,
            game_no: 1,
            port_a: first.p[0].port,
            port_b: first.p[1].port,
            last_frame: frames.last().map_or(0, |f| f.frame),
            last_game: false,
            swings: Vec::new(),
        };
        games += 1;
        for p in punishes(&frames, &g) {
            kills += usize::from(p.kill);
            let ok = candidate(&p, g.last_frame).is_some();
            all.push((autobracket_server::highlights::pick::score(&p), ok, p));
        }
    }
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let n = all.len();
    println!("games {games}, punishes {n}, kills {kills}, 2+ hit {}", all.iter().filter(|x| x.1).count());
    for q in [10, 25, 50, 75, 90, 93, 95, 97, 99] {
        println!("p{q}: {:.3}", all[(n * q / 100).min(n - 1)].0);
    }
    for f in [0.6f32, 0.7, 0.8, 0.9, 1.0, 1.1, 1.2, 1.3, 1.5] {
        let k = all.iter().filter(|x| x.1 && x.0 >= f).count();
        let kk = all.iter().filter(|x| x.1 && x.0 >= f && x.2.kill).count();
        println!("floor {f}: {k} ({:.1}%), kills {kk}", 100.0 * k as f32 / n as f32);
    }
}
