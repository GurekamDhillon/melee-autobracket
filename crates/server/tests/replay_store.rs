//! Stored replays as `.slpz` (`replay_store`): the codec on the repo's fixture replays, the
//! in-place compression and its verification, and the migration's batches (resume, idempotence).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use autobracket_server::replay_store::{self, Compressed};

/// The repo's real fixture replays (the stats engine's conversion fixtures), sorted by name.
fn fixtures() -> Vec<(String, Vec<u8>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../stats_engine/tests/fixtures/conv");
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "slp"))
        .map(|p| (p.file_name().unwrap().to_str().unwrap().to_owned(), std::fs::read(&p).unwrap()))
        .collect();
    out.sort();
    assert!(out.len() >= 10, "fixture replays found: {}", out.len());
    out
}

fn fixture() -> Vec<u8> {
    fixtures().remove(0).1
}

/// Files in `dir` (names), sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

fn put(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.to_owned()
}

#[test]
fn fixtures_round_trip_and_shrink() {
    let (mut before, mut after) = (0usize, 0usize);
    for (name, slp) in fixtures() {
        let z = replay_store::encode(&slp).unwrap();
        assert_eq!(replay_store::decode(&z).unwrap(), slp, "{name} round trip");
        assert!(z.len() < slp.len(), "{name} shrinks");
        println!("{name}: {} -> {} bytes ({:.1}x)", slp.len(), z.len(), slp.len() as f64 / z.len() as f64);
        before += slp.len();
        after += z.len();
    }
    println!("total: {before} -> {after} bytes ({:.1}x)", before as f64 / after as f64);
}

#[tokio::test]
async fn compress_replaces_the_slp_with_a_verified_slpz() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = fixture();
    let slp = put(&dir.path().join("abc.slp"), &bytes);
    let got = replay_store::compress(&slp).unwrap();
    let z = std::fs::read(dir.path().join("abc.slpz")).unwrap();
    assert_eq!(got, Compressed::Done { slp: bytes.len() as u64, slpz: z.len() as u64 });
    assert_eq!(names(dir.path()), ["abc.slpz"], "the .slp is gone, no temporary file is left");
    assert_eq!(replay_store::decode(&z).unwrap(), bytes);
    // Every reader still takes the `.slp` name.
    assert_eq!(replay_store::read_blocking(&slp).unwrap(), bytes);
    assert_eq!(replay_store::read(&slp).await.unwrap(), bytes);
    assert!(replay_store::exists_blocking(&slp));
    assert!(replay_store::exists(&slp).await);
    // Again: nothing to do.
    assert_eq!(replay_store::compress(&slp).unwrap(), Compressed::Already);
    assert_eq!(names(dir.path()), ["abc.slpz"]);
}

#[tokio::test]
async fn reads_take_an_uncompressed_slp_and_report_a_missing_one() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = fixture();
    let slp = put(&dir.path().join("abc.slp"), &bytes);
    assert_eq!(replay_store::read_blocking(&slp).unwrap(), bytes);
    assert_eq!(replay_store::read(&slp).await.unwrap(), bytes);
    let none = dir.path().join("none.slp");
    assert_eq!(replay_store::read_blocking(&none).unwrap_err().kind(), std::io::ErrorKind::NotFound);
    assert_eq!(replay_store::read(&none).await.unwrap_err().kind(), std::io::ErrorKind::NotFound);
    assert!(!replay_store::exists_blocking(&none));
    assert!(!replay_store::exists(&none).await);
    assert_eq!(replay_store::compress(&none).unwrap(), Compressed::Missing);
}

#[test]
fn a_file_that_does_not_compress_stays_a_slp() {
    let dir = tempfile::tempdir().unwrap();
    let slp = put(&dir.path().join("bad.slp"), b"not a replay");
    assert!(replay_store::compress(&slp).is_err());
    assert_eq!(names(dir.path()), ["bad.slp"], "kept, nothing else written");
    assert_eq!(replay_store::read_blocking(&slp).unwrap(), b"not a replay");
}

#[tokio::test]
async fn an_upload_that_does_not_compress_is_kept_as_a_slp() {
    let dir = tempfile::tempdir().unwrap();
    let slp = put(&dir.path().join("bad.slp"), b"not a replay");
    replay_store::compress_upload(slp.clone()).await;
    assert_eq!(names(dir.path()), ["bad.slp"]);
    let good = put(&dir.path().join("good.slp"), &fixture());
    replay_store::compress_upload(good).await;
    assert_eq!(names(dir.path()), ["bad.slp", "good.slpz"]);
}

#[test]
fn a_run_stopped_after_the_rename_is_finished_from_the_kept_slpz() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = fixture();
    let slp = put(&dir.path().join("abc.slp"), &bytes);
    let z = replay_store::encode(&bytes).unwrap();
    put(&dir.path().join("abc.slpz"), &z);
    let got = replay_store::compress(&slp).unwrap();
    assert_eq!(got, Compressed::Done { slp: bytes.len() as u64, slpz: z.len() as u64 });
    assert_eq!(names(dir.path()), ["abc.slpz"]);
}

#[test]
fn a_slpz_that_does_not_match_the_slp_is_rewritten_not_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let all = fixtures();
    let slp = put(&dir.path().join("abc.slp"), &all[0].1);
    // Another replay's slpz under this name, then a truncated one.
    for wrong in [replay_store::encode(&all[1].1).unwrap(), replay_store::encode(&all[0].1).unwrap()[..100].to_vec()] {
        put(&slp, &all[0].1);
        put(&dir.path().join("abc.slpz"), &wrong);
        assert!(matches!(replay_store::compress(&slp).unwrap(), Compressed::Done { .. }));
        assert_eq!(names(dir.path()), ["abc.slpz"]);
        assert_eq!(replay_store::read_blocking(&slp).unwrap(), all[0].1);
    }
}

#[test]
fn write_slp_puts_the_whole_file_under_its_name_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let slp = dir.path().join("ladder/7/aa.slp");
    replay_store::write_slp(&slp, &fixture()).unwrap();
    assert_eq!(std::fs::read(&slp).unwrap(), fixture());
    assert_eq!(names(&dir.path().join("ladder/7")), ["aa.slp"]);
}

#[test]
fn malformed_input_is_an_error_not_a_panic() {
    let z = replay_store::encode(&fixture()).unwrap();
    for cut in [24, 40, z.len() / 2] {
        assert!(replay_store::decode(&z[..cut]).is_err());
    }
    let mut bad = z.clone();
    bad[4..20].fill(0xff);
    assert!(replay_store::decode(&bad).is_err());
    let mut slp = fixture();
    slp[15..20].fill(0xff);
    assert!(replay_store::encode(&slp).is_err());
}

#[cfg(unix)]
#[test]
fn an_unreadable_subdirectory_is_skipped() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("replays");
    let slp = put(&root.join("ladder/1/aa.slp"), &fixture());
    let locked = root.join("lost+found");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let b = replay_store::compress_batch(&root, None, 10);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(b.unwrap().compressed, 1);
    assert!(!slp.exists());
}

#[test]
fn reading_prefers_the_slp_while_both_are_there() {
    let dir = tempfile::tempdir().unwrap();
    let all = fixtures();
    let slp = put(&dir.path().join("abc.slp"), &all[0].1);
    put(&dir.path().join("abc.slpz"), &replay_store::encode(&all[1].1).unwrap());
    assert_eq!(replay_store::read_blocking(&slp).unwrap(), all[0].1);
}

/// A replay directory as the server lays it out: ladder copies, tournament uploads, the
/// staging area, a clip, and one file that is not a replay. Answers the `.slp` bytes by path.
fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let all = fixtures();
    let mut stored = Vec::new();
    for (i, rel) in ["ladder/1/aa.slp", "ladder/1/bb.slp", "ladder/12/cc.slp", "3/4/5/0.slp", "3/4/5/1.slp"]
        .into_iter()
        .enumerate()
    {
        stored.push((put(&root.join(rel), &all[i].1), all[i].1.clone()));
    }
    put(&root.join(".incoming/upload-00.tmp"), &all[0].1);
    put(&root.join("ladder-clips/1-aa.mp4"), b"mp4");
    put(&root.join("ladder/2/bad.slp"), b"not a replay");
    stored
}

fn all_files(root: &Path) -> Vec<String> {
    fn go(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().into_string().unwrap();
            let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            if e.file_type().unwrap().is_dir() {
                go(&e.path(), &rel, out);
            } else {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    go(root, "", &mut out);
    out.sort();
    out
}

/// [`tree`] once migrated.
fn expected_after() -> Vec<&'static str> {
    vec![
        ".incoming/upload-00.tmp",
        "3/4/5/0.slpz",
        "3/4/5/1.slpz",
        "ladder-clips/1-aa.mp4",
        "ladder/1/aa.slpz",
        "ladder/1/bb.slpz",
        "ladder/12/cc.slpz",
        "ladder/2/bad.slp",
    ]
}

#[test]
fn migration_batches_compress_everything_once_and_skip_what_is_not_a_replay() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("replays");
    let stored = tree(&root);
    let (mut after, mut compressed, mut failed, mut runs) = (None::<String>, 0, Vec::new(), 0);
    loop {
        let b = replay_store::compress_batch(&root, after.as_deref(), 2).unwrap();
        runs += 1;
        compressed += b.compressed;
        assert_eq!(b.bytes_after > 0, b.compressed > 0);
        failed.extend(b.failed);
        match b.next {
            Some(n) => after = Some(n),
            None => break,
        }
    }
    assert_eq!(runs, 3, "6 .slp files, 2 a batch");
    assert_eq!(compressed, 5);
    assert_eq!(failed, ["ladder/2/bad.slp"]);
    assert_eq!(all_files(&root), expected_after());
    for (slp, bytes) in &stored {
        assert_eq!(&replay_store::read_blocking(slp).unwrap(), bytes);
    }
    // Run again: nothing left to do.
    let b = replay_store::compress_batch(&root, None, 100).unwrap();
    assert_eq!((b.compressed, b.failed.len(), b.next), (0, 1, None));
    assert_eq!(all_files(&root), expected_after());
}

#[test]
fn an_interrupted_migration_resumes_from_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("replays");
    let stored = tree(&root);
    // The first batch only, then the run stops.
    let b = replay_store::compress_batch(&root, None, 2).unwrap();
    assert_eq!(b.compressed, 2);
    assert!(b.next.is_some());
    // A stop inside the next file: its `.slpz` renamed in place, the `.slp` not yet removed; and
    // a temporary file of a run that died mid-write, an hour old.
    let (slp, bytes) = &stored[2];
    put(&replay_store::slpz_path(slp), &replay_store::encode(bytes).unwrap());
    let tmp = put(&root.join("ladder/12/.cc-0011223344556677.slpz.tmp"), b"partial");
    let f = std::fs::File::options().write(true).open(&tmp).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(2 * 3600)).unwrap();
    drop(f);
    let fresh = put(&root.join("ladder/12/.dd-8899aabbccddeeff.slpz.tmp"), b"being written");
    // Started again from scratch.
    let b = replay_store::compress_batch(&root, None, 100).unwrap();
    assert_eq!(b.compressed, 3, "the two left and the one stopped halfway");
    assert_eq!(b.removed_tmp, 1);
    assert_eq!(b.next, None);
    assert!(fresh.exists(), "a recent temporary file may belong to a running compression");
    std::fs::remove_file(fresh).unwrap();
    assert_eq!(all_files(&root), expected_after());
    for (slp, bytes) in &stored {
        assert_eq!(&replay_store::read_blocking(slp).unwrap(), bytes);
    }
}

#[test]
fn a_missing_replay_directory_is_an_empty_batch() {
    let dir = tempfile::tempdir().unwrap();
    let b = replay_store::compress_batch(&dir.path().join("none"), None, 10).unwrap();
    assert_eq!((b.compressed, b.next), (0, None));
}
