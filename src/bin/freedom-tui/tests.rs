//! The app drawn on a simulated terminal and driven by key events. Nothing
//! reads the engine's messages, so each test sets the state it needs.

use crate::app::{App, Pane, Phase, Row, Tab};
use crate::conn::{Conn, Msg};
use freedom::model::{Entry, ViewNode};
use freedom::proto::{Reply, Summary};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;
use std::sync::mpsc;

fn entry(path: &str, size: u64, kind: u8) -> Entry {
    serde_json::from_value(serde_json::json!({ "path": path, "size": size, "items": 1, "kind": kind, "is_dir": kind > 0 })).unwrap()
}

fn node(path: &str, size: u64, children: Vec<ViewNode>) -> ViewNode {
    let name = path.rsplit('/').next().unwrap();
    let mut v = serde_json::json!({ "path": path, "name": name, "size": size, "items": 1, "rec": 0, "kind": 0, "is_dir": true, "other": false, "children": [] });
    v["children"] = serde_json::to_value(children).unwrap();
    serde_json::from_value(v).unwrap()
}

/// An app showing /r with two folders, one reclaimable entry and one file.
fn ready() -> App {
    let (tx, _rx) = mpsc::channel();
    let mut a = App::new(Conn::spawn(tx.clone()).unwrap(), tx);
    a.phase = Phase::Ready;
    a.focus = Pane::Map;
    a.cur = "/r".into();
    a.summary = Some(Summary { root: "/r".into(), size: 100, items: 4, errors: 0, elapsed_ms: 0, cancelled: false, from_index: false });
    let one = node("/r/one", 60, vec![node("/r/one/a", 40, vec![]), node("/r/one/b", 20, vec![])]);
    let two = node("/r/two", 40, vec![node("/r/two/c", 30, vec![]), node("/r/two/d", 10, vec![])]);
    a.view = Some(node("/r", 100, vec![one, two]));
    a.rec = vec![entry("/r/one/node_modules", 40, 1)];
    a.files = vec![entry("/r/two/movie.mov", 30, 0)];
    a
}

fn screen(a: &mut App, w: u16, h: u16) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let b = t.backend().buffer();
    (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol()).collect()).collect()
}

fn key(a: &mut App, c: KeyCode) {
    a.handle(Msg::Input(Event::Key(KeyEvent::new(c, KeyModifiers::NONE))));
}

#[test]
fn the_map_is_usable_at_every_size() {
    for w in [60, 70, 77, 78, 80, 100, 117, 118, 160] {
        for h in [12, 24, 50] {
            for focus in [Pane::Side, Pane::Map, Pane::List] {
                let mut a = ready();
                a.focus = focus;
                screen(&mut a, w, h);
                let cols = a.tiles.iter().map(|t| t.area.x + t.area.width).max().unwrap() - a.tiles.iter().map(|t| t.area.x).min().unwrap();
                assert!(cols >= 15, "map is {cols} columns wide at {w}x{h}");
            }
        }
    }
}

#[test]
fn a_narrow_terminal_shows_the_focused_pane() {
    let mut a = ready();
    let map = screen(&mut a, 80, 24).join("\n");
    assert!(!map.contains("disks") && map.contains("reclaimable"), "{map}");
    a.focus = Pane::Side;
    let side = screen(&mut a, 80, 24).join("\n");
    assert!(side.contains("disks") && !side.contains("reclaimable"), "{side}");
}

#[test]
fn the_side_list_scrolls_to_the_cursor() {
    let mut a = ready();
    a.loading.boot = false;
    a.focus = Pane::Side;
    a.indexes = (0..6).map(|i| freedom::index::Saved { root: format!("/saved{i}").into(), saved_at: std::time::SystemTime::now(), size: 1, items: 1 }).collect();
    a.side_cursor = 5;
    let s = screen(&mut a, 120, 20).join("\n");
    assert!(s.contains("▸ saved5"), "{s}");
}

#[test]
fn switching_lists_clears_the_checks() {
    let mut a = ready();
    a.focus = Pane::List;
    screen(&mut a, 120, 30);
    key(&mut a, KeyCode::Char('a'));
    assert_eq!(a.checked.len(), 1);
    key(&mut a, KeyCode::Char('f'));
    assert!(a.tab == Tab::Files && a.checked.is_empty());
    // The files list can be checked too.
    screen(&mut a, 120, 30);
    key(&mut a, KeyCode::Char('a'));
    assert_eq!(a.checked.iter().cloned().collect::<Vec<_>>(), [PathBuf::from("/r/two/movie.mov")]);
}

#[test]
fn trash_key_does_nothing_from_the_disks_pane() {
    let mut a = ready();
    a.sel = Some("/r/one".into());
    a.focus = Pane::Side;
    key(&mut a, KeyCode::Char('x'));
    assert!(a.job.is_none());
    key(&mut a, KeyCode::Char('D'));
    assert!(a.modal.is_none());
    a.focus = Pane::Map;
    key(&mut a, KeyCode::Char('x'));
    assert!(a.job.is_some());
}

#[test]
fn wide_names_keep_the_size_column() {
    let mut a = ready();
    a.focus = Pane::List;
    a.grouped = false;
    a.rec = vec![entry("/r/文档文档文档文档文档文档文档文档文档文档文档文档", 5_000_000, 1)];
    let size = freedom::model::bytes(5_000_000);
    let s = screen(&mut a, 120, 30);
    assert!(matches!(a.rows[0], Row::Item { .. }));
    let row = &s[5];
    assert!(row.trim_end().ends_with(&size) && row.contains('…'), "{row}");
}

#[test]
fn keys_win_over_a_resting_pointer() {
    let mut a = ready();
    screen(&mut a, 120, 30);
    a.hover = Some("/r/one/a".into());
    key(&mut a, KeyCode::Right);
    assert!(a.sel.is_some());
    assert_eq!(a.focus_chain().first(), a.sel.as_ref());
}

#[test]
fn esc_selects_the_folder_around_a_block() {
    let mut a = ready();
    screen(&mut a, 160, 50);
    a.sel = Some("/r/two/c".into());
    key(&mut a, KeyCode::Esc);
    assert_eq!(a.sel, Some("/r/two".into()));
    key(&mut a, KeyCode::Esc);
    assert_eq!(a.sel, None);
}

#[test]
fn notices_show_in_every_pane_until_the_next_key() {
    for focus in [Pane::Side, Pane::Map, Pane::List] {
        let mut a = ready();
        a.focus = focus;
        a.sel = Some("/r/one".into());
        a.notice = Some("something failed".into());
        assert!(screen(&mut a, 80, 24)[23].contains("something failed"));
        key(&mut a, KeyCode::Down);
        assert!(!screen(&mut a, 80, 24).join("").contains("something failed"));
    }
}

#[test]
fn the_access_warning_goes_away_once_granted() {
    let mut a = ready();
    a.access = false;
    for _ in 0..40 {
        a.handle(Msg::Tick);
    }
    // Ids count up from 1, so the access request is one of the first few.
    for id in 1..20 {
        a.handle(Msg::Reply(id, Reply::Access(true)));
    }
    assert!(a.access);
}
