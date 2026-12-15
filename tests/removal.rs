//! Drives the real engine process and checks that what it reports stays true
//! after a removal. HOME points at a temp folder and only permanent deletes
//! are used, so the user's own trash and saved indexes are never touched.
#![cfg(unix)]

use freedom::proto::{Envelope, Event, RemoveMode, Request};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const MB: usize = 1 << 20;

struct Engine {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Event>,
    home: PathBuf,
}

impl Engine {
    fn start(name: &str) -> Self {
        let home = std::env::temp_dir().canonicalize().unwrap().join(format!("freedom-test-{name}-{}", std::process::id()));
        fs::create_dir_all(home.join(".Trash")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_freedom"))
            .arg("--engine")
            .env("HOME", &home)
            .env_remove("XDG_CACHE_HOME")
            .env_remove("XDG_DATA_HOME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                let env: Envelope<serde_json::Value> = serde_json::from_str(&line).unwrap();
                // Replies have an id; only events matter here.
                if env.id == 0 && tx.send(serde_json::from_value(env.body).unwrap()).is_err() {
                    break;
                }
            }
        });
        Self { child, stdin, rx, home }
    }

    fn file(&self, rel: &str, size: usize) -> PathBuf {
        let p = self.home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, vec![1u8; size]).unwrap();
        p
    }

    fn send(&mut self, body: Request) {
        writeln!(self.stdin, "{}", serde_json::to_string(&Envelope { id: 1, body }).unwrap()).unwrap();
    }

    /// The first event `f` accepts, or a panic after `secs`.
    fn wait<T>(&self, what: &str, secs: u64, mut f: impl FnMut(Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(ev) => {
                    if let Some(v) = f(ev) {
                        return v;
                    }
                }
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    }

    fn open(&mut self) {
        let path = self.home.clone();
        self.send(Request::Open { path, rescan: true });
        self.wait("Ready", 10, |ev| matches!(ev, Event::Ready { .. }).then_some(()));
    }

    fn delete(&mut self, paths: &[&Path]) {
        let paths = paths.iter().map(|p| p.to_path_buf()).collect();
        self.send(Request::Remove { paths, mode: RemoveMode::Delete });
    }

    /// Wait until the engine announces a tree of about `mb` megabytes. Sizes,
    /// not file counts: the engine's own small index file is under HOME too.
    fn wait_size(&self, what: &str, mb: usize) {
        let want = (mb * MB) as u64..(mb * MB + MB / 2) as u64;
        self.wait(what, 10, |ev| matches!(ev, Event::TreeChanged { size, .. } if want.contains(&size)).then_some(()))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::set_permissions(self.home.join("code"), fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&self.home);
    }
}

#[test]
fn the_tree_is_updated_before_the_job_is_reported_done() {
    let mut e = Engine::start("order");
    let gone = e.file("code/gone.bin", 2 * MB);
    e.file("code/kept.bin", 3 * MB);
    e.open();
    e.delete(&[&gone]);
    let mut seen = None;
    e.wait("JobDone", 10, |ev| match ev {
        Event::TreeChanged { items, size, .. } => {
            seen = Some((items, size));
            None
        }
        Event::JobDone { removed, .. } => {
            assert_eq!(removed, 1);
            Some(())
        }
        _ => None,
    });
    let (items, size) = seen.expect("no TreeChanged before JobDone");
    assert_eq!(items, 1);
    assert!((3 * MB as u64..4 * MB as u64).contains(&size), "size {size}");
}

/// Trashing from a home folder moves bytes to a place inside the same root.
#[test]
fn the_trash_folder_is_read_again_after_a_removal() {
    let mut e = Engine::start("trash");
    let gone = e.file("code/gone.bin", 2 * MB);
    e.file("code/kept.bin", 3 * MB);
    e.open();
    e.file(".Trash/moved.bin", 2 * MB);
    e.delete(&[&gone]);
    e.wait_size("the tree without the file", 3);
    e.wait_size("the tree with the new trash content", 5);
}

/// The folder's content goes, but the folder itself cannot be removed.
#[test]
fn a_folder_deleted_halfway_shows_what_is_left() {
    let mut e = Engine::start("partial");
    for i in 0..5 {
        e.file(&format!("code/stuck/deep/{i}.bin"), MB);
    }
    e.file("code/kept.bin", MB);
    e.open();
    fs::set_permissions(e.home.join("code"), fs::Permissions::from_mode(0o555)).unwrap();
    let stuck = e.home.join("code/stuck");
    e.delete(&[&stuck]);
    e.wait("JobDone", 10, |ev| match ev {
        Event::JobDone { removed, failed, .. } => {
            assert_eq!((removed, failed.len()), (0, 1));
            Some(())
        }
        _ => None,
    });
    e.wait_size("only the file that is left", 1);
}
