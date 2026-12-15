//! Drawing for the terminal UI, in the window's visual language: two values
//! only (the terminal's own foreground and background), dim for secondary
//! text, hatching (`│`) whose density follows size, and solid reversed
//! blocks for what tools can rebuild.

use crate::app::{App, Modal, Pane, Phase, Row, Tab, Target, Tile};
use freedom::model::{self, ViewNode, bytes, count};
use freedom::proto::RemoveMode;
use freedom::treemap::{Rect as FRect, squarify};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use std::path::{Path, PathBuf};

const SIDE_W: u16 = 30;
const LIST_W: u16 = 46;
/// Narrower than this, the map shares the screen with one side pane only.
const WIDE: u16 = SIDE_W + LIST_W + 42;

fn plain() -> Style {
    Style::new()
}
fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}
fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}
fn inv() -> Style {
    Style::new().add_modifier(Modifier::REVERSED)
}

/// Terminal columns `s` takes: CJK and emoji take two per character.
fn cols(s: &str) -> usize {
    Span::raw(s).width()
}

/// The longest run of `chars` that fits in `w` columns.
fn take_cols(chars: impl Iterator<Item = char>, w: usize) -> Vec<char> {
    let mut left = w;
    chars
        .take_while(|c| {
            let n = cols(c.encode_utf8(&mut [0; 4]));
            let fits = n <= left;
            left = left.saturating_sub(n);
            fits
        })
        .collect()
}

/// Cut `s` to `w` columns, ending in `…` when cut.
fn fit(s: &str, w: usize) -> String {
    if cols(s) <= w {
        s.to_string()
    } else if w == 0 {
        String::new()
    } else {
        take_cols(s.chars(), w - 1).into_iter().chain(std::iter::once('…')).collect()
    }
}

/// Cut from the left, keeping the end of a path visible.
fn fit_left(s: &str, w: usize) -> String {
    if cols(s) <= w {
        s.to_string()
    } else if w == 0 {
        String::new()
    } else {
        std::iter::once('…').chain(take_cols(s.chars().rev(), w - 1).into_iter().rev()).collect()
    }
}

fn put(buf: &mut Buffer, x: u16, y: u16, s: &str, w: u16, style: Style) {
    if w > 0 {
        buf.set_stringn(x, y, s, w as usize, style);
    }
}

/// Left and right text on one line of `area`.
fn line_lr(buf: &mut Buffer, area: Rect, y: u16, left: &str, ls: Style, right: &str, rs: Style) {
    let rw = cols(&right) as u16;
    let lw = area.width.saturating_sub(rw + 1);
    put(buf, area.x, y, &fit(left, lw as usize), lw, ls);
    if rw <= area.width {
        put(buf, area.x + area.width - rw, y, right, rw, rs);
    }
}

fn hline(buf: &mut Buffer, x: u16, y: u16, w: u16, ch: &str, style: Style) {
    for i in 0..w {
        if let Some(c) = buf.cell_mut((x + i, y)) {
            c.set_symbol(ch).set_style(style);
        }
    }
}

fn vline(buf: &mut Buffer, x: u16, y: u16, h: u16, style: Style) {
    for i in 0..h {
        if let Some(c) = buf.cell_mut((x, y + i)) {
            c.set_symbol("│").set_style(style);
        }
    }
}

impl App {
    pub fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        self.build_targets();
        self.build_rows();
        let buf = f.buffer_mut();
        if area.width < 60 || area.height < 12 {
            put(buf, 0, 0, "freedom needs at least 60×12", area.width, plain());
            return;
        }
        let status = Rect::new(0, 0, area.width, 1);
        let help = Rect::new(0, area.height - 1, area.width, 1);
        let body_h = area.height - 3;
        let wide = area.width >= WIDE;
        let left_w = if wide || self.focus == Pane::Side || self.phase == Phase::Start { SIDE_W } else { 0 };
        let right_w = if self.phase != Phase::Start && (wide || left_w == 0) { LIST_W.min(area.width - 21) } else { 0 };
        let side = Rect::new(0, 2, left_w, body_h - 1);
        let x0 = if left_w > 0 { left_w + 1 } else { 0 };
        let center = Rect::new(x0, 2, area.width - x0 - if right_w > 0 { right_w + 1 } else { 0 }, body_h - 1);
        let right = Rect::new(area.width - right_w, 2, right_w, body_h - 1);

        self.draw_status(buf, status);
        hline(buf, 0, 1, area.width, "─", plain());
        hline(buf, 0, area.height - 2, area.width, "─", plain());
        if left_w > 0 {
            vline(buf, left_w, 2, body_h - 1, plain());
        }
        if right_w > 0 {
            vline(buf, area.width - right_w - 1, 2, body_h - 1, plain());
        }
        // A hidden pane takes no clicks.
        self.side_rows.clear();
        self.list_area = Rect::default();
        if left_w > 0 {
            self.draw_side(buf, side);
        }
        match self.phase {
            Phase::Start => self.draw_welcome(buf, center),
            Phase::Scanning => {
                self.draw_center(buf, center);
                if right_w > 0 {
                    self.draw_finds(buf, right);
                }
            }
            Phase::Ready => {
                self.draw_center(buf, center);
                if right_w > 0 {
                    self.draw_list(buf, right);
                }
            }
        }
        self.draw_help(buf, help);
        if let Some(m) = &self.modal {
            draw_modal(buf, area, m, self);
        }
    }

    // ---------- top bar ----------

    fn draw_status(&self, buf: &mut Buffer, a: Rect) {
        let mut parts: Vec<(String, Style)> = vec![(" freedom ".into(), bold())];
        if self.phase == Phase::Scanning {
            let s = &self.snap;
            parts.push((format!("{} scanning", self.spinner()), plain()));
            parts.push((format!("files {}", count(s.files)), plain()));
            parts.push((format!("folders {}", count(s.dirs)), plain()));
            parts.push((format!("size {}", bytes(s.bytes)), plain()));
            parts.push((format!("unreadable {}", count(s.errors)), dim()));
            parts.push((format!("{:.1} s", s.elapsed_ms as f32 / 1000.0), dim()));
        } else if let Some(s) = self.summary.as_ref().filter(|_| self.phase == Phase::Ready) {
            if let Some(v) = &self.volume {
                parts.push((format!("{} free of {}", bytes(v.available), bytes(v.total)), plain()));
            }
            parts.push((format!("{} files", count(s.items)), plain()));
            if s.errors > 0 {
                parts.push((format!("{} unreadable", count(s.errors)), dim()));
            }
            if s.cancelled {
                parts.push(("partial scan".into(), dim()));
            }
            let st = if self.refreshing {
                format!("{} updating index", self.spinner())
            } else {
                self.updated.map(|t| format!("{}updated {}", if self.watching { "watching · " } else { "" }, freedom::index::ago(t))).unwrap_or_default()
            };
            if !st.is_empty() {
                parts.push((st, dim()));
            }
        } else if let Some(p) = &self.opening {
            parts.push((format!("{} opening {}", self.spinner(), p.display()), dim()));
        }
        let mut x = a.x;
        for (i, (t, st)) in parts.iter().enumerate() {
            if i > 1 {
                put(buf, x, a.y, " │ ", 3, dim());
                x += 3;
            } else if i == 1 {
                put(buf, x, a.y, " ", 1, plain());
                x += 1;
            }
            let w = (a.x + a.width).saturating_sub(x);
            put(buf, x, a.y, t, w, *st);
            x += cols(&t) as u16;
            if x >= a.x + a.width {
                break;
            }
        }
    }

    // ---------- left: disks, folders, trash ----------

    fn draw_side(&mut self, buf: &mut Buffer, a: Rect) {
        let focus = self.focus == Pane::Side;
        let active = self.active_root();
        let mut y = a.y;
        let x = a.x + 1;
        let w = a.width.saturating_sub(2);
        put(buf, x, y, "disks", w, dim());
        y += 1;
        if self.loading.boot {
            put(buf, x, y + 1, &format!("{} loading disks", self.spinner()), w, dim());
            y += 2;
        }
        let trash_h: u16 = 3;
        let limit = a.y + a.height - trash_h - if self.access { 0 } else { 3 };
        // name, path, status line, usage bar for volumes, then a gap.
        let lines_of = |t: &Target| if t.usage.is_some() { 4 } else { 3 };
        // Skip rows from the top until the cursor's row fits.
        let mut first = 0;
        while first < self.side_cursor && y + self.targets[first..=self.side_cursor].iter().map(|t| lines_of(t) + 1).sum::<u16>() > limit + 1 {
            first += 1;
        }
        for i in first..self.targets.len() {
            let t = &self.targets[i];
            let lines = lines_of(t);
            if y + lines > limit {
                break;
            }
            let is_active = active.as_ref() == Some(&t.path);
            let is_cursor = focus && self.side_cursor == i;
            let row = Rect::new(a.x, y, a.width, lines);
            if is_active {
                buf.set_style(row, inv());
            }
            let st = |s: Style| if is_active { s.add_modifier(Modifier::REVERSED) } else { s };
            put(buf, a.x, y, if is_cursor { "▸" } else { " " }, 1, st(bold()));
            put(buf, x + 1, y, &fit(&t.name, w as usize - 1), w - 1, st(bold()));
            put(buf, x + 1, y + 1, &fit_left(&t.path.display().to_string(), w as usize - 1), w - 1, st(dim()));
            let meta = if self.opening.as_ref() == Some(&t.path) { format!("{} opening", self.spinner()) } else { t.meta.clone() };
            put(buf, x + 1, y + 2, &fit(&meta, w as usize - 1), w - 1, st(dim()));
            if let Some(frac) = t.usage {
                let bw = w.saturating_sub(1);
                let used = (frac * bw as f32).round() as u16;
                let bar: String = (0..bw).map(|i| if i < used { '│' } else { '·' }).collect();
                put(buf, x + 1, y + 3, &bar, bw, st(plain()));
            }
            self.side_rows.push((row, i));
            y += lines + 1;
        }
        // Trash at the bottom.
        let ty = a.y + a.height - trash_h;
        hline(buf, a.x, ty, a.width, "─", dim());
        let size = match (self.loading.trash, self.trash) {
            (true, None) => format!("{} measuring", self.spinner()),
            (_, Some((0, _))) => "empty".into(),
            (_, Some((b, n))) => format!("{} · {} files", bytes(b), count(n)),
            (false, None) => "needs full disk access".into(),
        };
        if let Some(j) = self.job.as_ref().filter(|j| j.trash) {
            line_lr(buf, Rect::new(x, ty + 1, w, 1), ty + 1, "trash", bold(), &format!("{} emptying {}", self.spinner(), bytes(j.freed)), dim());
        } else {
            line_lr(buf, Rect::new(x, ty + 1, w, 1), ty + 1, "trash", bold(), &size, dim());
        }
        put(buf, x, ty + 2, "E  empty trash…", w, dim());
        if !self.access {
            let fy = ty - 3;
            put(buf, x, fy, "full disk access is off", w, bold());
            put(buf, x, fy + 1, "grant it in system settings ›", w, dim());
            put(buf, x, fy + 2, "privacy & security", w, dim());
        }
    }

    fn draw_welcome(&self, buf: &mut Buffer, a: Rect) {
        let x = a.x + 4;
        let y = a.y + a.height / 3;
        let w = a.width.saturating_sub(8);
        put(buf, x, y, "freedom", w, bold());
        put(buf, x, y + 2, "find what fills the disk.", w, dim());
        put(buf, x, y + 3, "reclaim what your tools can rebuild.", w, dim());
        let hint = match &self.opening {
            Some(p) => format!("{} opening {}", self.spinner(), p.display()),
            None => "pick a disk on the left (enter), or press / to type a folder.".into(),
        };
        put(buf, x, y + 5, &fit(&hint, w as usize), w, plain());
    }

    // ---------- middle: path bar, map, detail ----------

    fn draw_center(&mut self, buf: &mut Buffer, a: Rect) {
        let focus = self.focus == Pane::Map;
        // Path bar.
        let back = if self.can_back() { "‹" } else { " " };
        let fwd = if self.can_fwd() { "›" } else { " " };
        let (path, right) = if self.phase == Phase::Scanning {
            (self.scan_path.display().to_string(), fit_left(&self.snap.current, 40))
        } else {
            let r = self.here.as_ref().filter(|h| h.path == self.cur).map(|h| format!("{} · {} files", bytes(h.size), count(h.items))).unwrap_or_default();
            (self.cur.display().to_string(), r)
        };
        put(buf, a.x + 1, a.y, &format!("{back}{fwd}"), 2, bold());
        let bar = Rect::new(a.x + 4, a.y, a.width.saturating_sub(5), 1);
        line_lr(buf, bar, a.y, &fit_left(&path, bar.width as usize / 2 + 10), if focus { bold() } else { plain() }, &right, dim());
        let loading = (self.phase == Phase::Ready && self.loading.view) || self.phase == Phase::Scanning;
        hline(buf, a.x, a.y + 1, a.width, if loading { "╌" } else { "─" }, dim());
        if loading {
            let pos = (self.tick as u16 * 3) % a.width.max(1);
            hline(buf, a.x + pos, a.y + 1, 6.min(a.width - pos), "━", plain());
        }

        let map = Rect::new(a.x + 1, a.y + 2, a.width.saturating_sub(2), a.height.saturating_sub(5));
        let view = if self.phase == Phase::Scanning { self.snap.live.clone() } else { self.view.clone() };
        self.tiles.clear();
        match view {
            None => put(buf, map.x, map.y, if self.phase == Phase::Scanning { "reading the first folders…" } else { "loading map…" }, map.width, dim()),
            Some(v) if v.children.is_empty() => put(buf, map.x, map.y, if self.phase == Phase::Scanning { "reading the first folders…" } else { "this folder is empty." }, map.width, dim()),
            Some(v) => {
                let stale = self.phase == Phase::Ready && v.path != self.cur;
                let tiles = layout(&v, map);
                let chain = if stale || self.phase == Phase::Scanning { Vec::new() } else { self.focus_chain() };
                paint_map(buf, &tiles, &chain, stale);
                if !stale {
                    self.tiles = tiles;
                }
            }
        }
        self.draw_detail(buf, Rect::new(a.x + 1, a.y + a.height - 2, a.width.saturating_sub(2), 2));
    }

    fn draw_detail(&self, buf: &mut Buffer, a: Rect) {
        hline(buf, a.x - 1, a.y - 1, a.width + 2, "─", dim());
        if let Some(j) = self.job.as_ref().filter(|j| !j.trash) {
            let verb = if j.mode == RemoveMode::Trash { "moving to trash" } else { "deleting" };
            let freed = j.freed.min(j.total_bytes);
            let frac = if j.total_bytes > 0 { freed as f32 / j.total_bytes as f32 } else { 0.0 };
            line_lr(buf, a, a.y, &format!("{} {verb} {}/{}", self.spinner(), (j.done_items + 1).min(j.total_items), j.total_items), plain(), &format!("{} of {}", bytes(freed), bytes(j.total_bytes)), bold());
            let bw = a.width.saturating_sub(12);
            let fill = (frac * bw as f32).round() as u16;
            let bar: String = (0..bw).map(|i| if i < fill { '█' } else { '·' }).collect();
            put(buf, a.x, a.y + 1, &bar, bw, plain());
            put(buf, a.x + bw + 1, a.y + 1, if j.stopping { "stopping" } else { "c  stop" }, 11, dim());
            return;
        }
        if self.phase == Phase::Scanning {
            line_lr(buf, a, a.y, "▏▏▏ denser bars = larger   ███ solid = rebuilt by a tool", dim(), &format!("rebuildable so far {}", bytes(self.snap.rec)), bold());
            put(buf, a.x, a.y + 1, "s  stop and show results", a.width, dim());
            return;
        }
        if let Some(p) = &self.sel {
            put(buf, a.x, a.y, &fit_left(&p.display().to_string(), a.width as usize), a.width, plain());
            match self.selected.as_ref().filter(|s| &s.path == p) {
                Some(s) => {
                    let mut meta = bytes(s.size);
                    if s.is_dir {
                        meta.push_str(&format!(" · {} files", count(s.items)));
                    }
                    if s.kind > 0 {
                        meta.push_str(&format!(" · {} · rebuilt by {}", model::kind_label(s.kind), model::kind_regen(s.kind)));
                    }
                    let keys = if s.is_dir { "enter open · o reveal · x trash · D delete" } else { "o reveal · x trash · D delete" };
                    line_lr(buf, a, a.y + 1, &meta, bold(), keys, dim());
                }
                None => put(buf, a.x, a.y + 1, &format!("{} loading", self.spinner()), a.width, dim()),
            }
            return;
        }
        line_lr(buf, a, a.y + 1, "▏▏▏ denser bars = larger   ███ solid = rebuilt by a tool", dim(), "? keys", dim());
    }

    // ---------- right while scanning ----------

    fn draw_finds(&self, buf: &mut Buffer, a: Rect) {
        let x = a.x + 1;
        let w = a.width.saturating_sub(2);
        put(buf, x, a.y, "largest so far", w, dim());
        let root = &self.snap.root;
        let mut y = a.y + 2;
        for f in &self.snap.finds {
            if y + 1 >= a.y + a.height {
                break;
            }
            let rel = Path::new(&f.path).strip_prefix(root).map(|p| p.display().to_string()).unwrap_or_else(|_| f.path.clone());
            let st = if f.kind > 0 { inv() } else { plain() };
            if f.kind > 0 {
                buf.set_style(Rect::new(a.x, y, a.width, 1), inv());
            }
            line_lr(buf, Rect::new(x, y, w, 1), y, &fit_left(&rel, w as usize - 10), st, &bytes(f.size), st);
            y += 1;
        }
        if self.snap.finds.is_empty() {
            put(buf, x, y, &format!("{} waiting for the first folders", self.spinner()), w, dim());
        }
        line_lr(buf, Rect::new(x, a.y + a.height - 1, w, 1), a.y + a.height - 1, "rebuildable so far", dim(), &bytes(self.snap.rec), bold());
    }

    // ---------- right: lists ----------

    fn draw_list(&mut self, buf: &mut Buffer, a: Rect) {
        let focus = self.focus == Pane::List;
        let x = a.x + 1;
        let w = a.width.saturating_sub(2);
        // Tabs.
        let rec_total: u64 = self.rec.iter().map(|e| e.size).sum();
        let t1 = format!(" reclaimable {} ", bytes(rec_total));
        let t2 = " largest files ".to_string();
        let (s1, s2) = if self.tab == Tab::Reclaim { (inv(), dim()) } else { (dim(), inv()) };
        put(buf, a.x, a.y, &t1, a.width, s1);
        put(buf, a.x + cols(&t1) as u16 + 1, a.y, &t2, a.width.saturating_sub(cols(&t1) as u16 + 1), s2);
        // Head.
        let entries = self.entries().len();
        let noun = if self.tab == Tab::Reclaim { "folders tools can rebuild" } else { "largest files" };
        let head = if self.loading.lists { format!("{} loading", self.spinner()) } else { format!("{entries} {noun}") };
        line_lr(buf, Rect::new(x, a.y + 1, w, 1), a.y + 1, &head, dim(), if self.grouped { "by folder" } else { "flat" }, dim());
        hline(buf, a.x, a.y + 2, a.width, "─", dim());

        // Footer: selection total and actions.
        let foot_h: u16 = 3;
        let list = Rect::new(a.x, a.y + 3, a.width, a.height.saturating_sub(3 + foot_h));
        self.list_area = list;
        if self.rows.is_empty() {
            let msg = if self.loading.lists {
                "loading…"
            } else if self.tab == Tab::Reclaim {
                "nothing here that a tool can rebuild. press f for largest files."
            } else {
                "no files here."
            };
            put(buf, x, list.y, &fit(msg, w as usize), w, dim());
        }
        // Keep the cursor in view.
        let h = list.height as usize;
        if self.list_cursor < self.list_offset {
            self.list_offset = self.list_cursor;
        } else if h > 0 && self.list_cursor >= self.list_offset + h {
            self.list_offset = self.list_cursor + 1 - h;
        }
        let hover_chain: Vec<PathBuf> = self.hover.as_ref().map(|h| h.ancestors().map(Path::to_path_buf).collect()).unwrap_or_default();
        for (i, row) in self.rows.iter().enumerate().skip(self.list_offset).take(h) {
            let y = list.y + (i - self.list_offset) as u16;
            let cursor = focus && i == self.list_cursor;
            let lit = cursor || self.sel.as_deref() == Some(row.path()) || hover_chain.iter().any(|p| p == row.path());
            let st = if lit { inv() } else { plain() };
            if lit {
                buf.set_style(Rect::new(a.x, y, a.width, 1), inv());
            }
            match row {
                Row::Group { path, name, count, total, depth, paths } => {
                    let open = !self.collapsed.contains(path);
                    let all = paths.iter().all(|p| self.checked.contains(p));
                    let mut left = format!("{}{} ", "  ".repeat(*depth), if open { "▾" } else { "▸" });
                    left.push_str(if all { "[x] " } else { "[ ] " });
                    left.push_str(&format!("{name}/ {count}"));
                    let s = if *depth == 0 { st.add_modifier(Modifier::BOLD) } else { st };
                    line_lr(buf, Rect::new(x, y, w, 1), y, &left, s, &bytes(*total), s);
                }
                Row::Item { entry, base, depth } => {
                    let shown = entry.path.strip_prefix(base).map(|r| r.display().to_string()).unwrap_or_else(|_| entry.path.display().to_string());
                    let mut left = format!("{}  ", "  ".repeat(*depth));
                    left.push_str(if self.checked.contains(&entry.path) { "[x] " } else { "[ ] " });
                    let kind = if entry.kind > 0 { format!("  {}", model::kind_label(entry.kind)) } else { String::new() };
                    let size = bytes(entry.size);
                    let room = (w as usize).saturating_sub(cols(&left) + cols(&size) + 1);
                    let name_w = room.saturating_sub(cols(&kind)).max(room.min(12));
                    let name = fit_left(&shown, name_w);
                    let kind_fit = fit(&kind, room.saturating_sub(cols(&name)));
                    put(buf, x, y, &left, w, st);
                    let nx = x + cols(&left) as u16;
                    put(buf, nx, y, &name, w.saturating_sub(nx - x), st);
                    let kx = nx + cols(&name) as u16;
                    put(buf, kx, y, &kind_fit, w.saturating_sub(kx - x), if lit { st } else { dim() });
                    put(buf, x + w - cols(&size) as u16, y, &size, cols(&size) as u16, st);
                }
            }
        }
        // Footer.
        let fy = a.y + a.height - foot_h;
        hline(buf, a.x, fy, a.width, "─", dim());
        let n = self.checked.len();
        let size: u64 = self.entries().iter().filter(|e| self.checked.contains(&e.path)).map(|e| e.size).sum();
        line_lr(buf, Rect::new(x, fy + 1, w, 1), fy + 1, &format!("{n} selected"), dim(), &bytes(size), bold());
        put(buf, x, fy + 2, &fit("space check · a all · x trash · D delete", w as usize), w, dim());
    }

    /// The keys of the focused pane, or the last notice until the next key.
    fn draw_help(&self, buf: &mut Buffer, a: Rect) {
        if let Some(n) = &self.notice {
            put(buf, a.x + 1, a.y, &fit(n, a.width as usize - 2), a.width - 2, bold());
            return;
        }
        let keys = match (self.phase, self.focus) {
            (Phase::Scanning, _) => "s stop · tab pane · q quit",
            (_, Pane::Side) => "↑↓ move · enter open · / type a folder · E empty trash · tab pane · ? keys · q quit",
            (_, Pane::Map) => "←↑↓→ move · enter open · esc up · [ ] back/forward · x trash · D delete · r rescan · tab pane · q quit",
            (_, Pane::List) => "↑↓ move · space check · ←→ fold · g group · f tab · x trash · D delete · tab pane · q quit",
        };
        put(buf, a.x + 1, a.y, &fit(keys, a.width as usize - 2), a.width - 2, dim());
    }
}

// ---------- treemap in cells ----------

fn layout(view: &ViewNode, a: Rect) -> Vec<Tile> {
    let mut out = Vec::new();
    let to_cells = |r: FRect| -> Rect {
        let x0 = r.x.round() as i32;
        let y0 = r.y.round() as i32;
        let x1 = (r.x + r.w).round() as i32;
        let y1 = (r.y + r.h).round() as i32;
        Rect::new(x0.max(0) as u16, y0.max(0) as u16, (x1 - x0).max(0) as u16, (y1 - y0).max(0) as u16)
    };
    let sizes: Vec<u64> = view.children.iter().map(|c| c.size).collect();
    let rects = squarify(&sizes, FRect { x: a.x as f32, y: a.y as f32, w: a.width as f32, h: a.height as f32 });
    for (top, r) in view.children.iter().zip(rects) {
        let c = to_cells(r);
        if c.width == 0 || c.height == 0 {
            continue;
        }
        let nested = !top.children.is_empty() && c.width >= 10 && c.height >= 5;
        out.push(Tile { area: c, node: top.clone(), frame: nested, parent: None });
        if nested {
            let inner = FRect { x: c.x as f32 + 1., y: c.y as f32 + 1., w: c.width as f32 - 2., h: c.height as f32 - 2. };
            let ks: Vec<u64> = top.children.iter().map(|k| k.size).collect();
            for (k, kr) in top.children.iter().zip(squarify(&ks, inner)) {
                let kc = to_cells(kr);
                if kc.width > 0 && kc.height > 0 {
                    out.push(Tile { area: kc, node: k.clone(), frame: false, parent: Some(top.path.clone()) });
                }
            }
        }
    }
    out
}

fn paint_map(buf: &mut Buffer, tiles: &[Tile], chain: &[PathBuf], stale: bool) {
    let max = tiles.iter().filter(|t| !t.frame).map(|t| t.node.size).max().unwrap_or(1).max(1);
    let target = tiles.iter().filter(|t| !t.node.other && chain.contains(&t.node.path)).max_by_key(|t| (t.parent.is_some(), !t.frame)).map(|t| t.node.path.clone());
    for t in tiles {
        let n = &t.node;
        let a = t.area;
        let sel = target.as_ref() == Some(&n.path);
        let bright = match &target {
            None => true,
            Some(g) => sel || t.parent.as_ref() == Some(g),
        };
        let base = if stale || !bright { dim() } else { plain() };
        if t.frame {
            draw_frame(buf, a, &n.name, &bytes(n.size), if sel { bold() } else { base });
            continue;
        }
        // Leave a one-cell gap on the right and bottom so tiles read apart.
        let w = if a.width > 1 { a.width - 1 } else { a.width };
        let h = if a.height > 1 { a.height - 1 } else { a.height };
        let body = Rect::new(a.x, a.y, w, h);
        let rec_frac = if n.size > 0 { n.rec as f32 / n.size as f32 } else { 0.0 };
        if n.kind > 0 {
            buf.set_style(body, base.add_modifier(Modifier::REVERSED));
            for yy in body.y..body.y + body.height {
                hline(buf, body.x, yy, body.width, " ", base.add_modifier(Modifier::REVERSED));
            }
        } else if n.other {
            for yy in body.y..body.y + body.height {
                hline(buf, body.x, yy, body.width, "·", dim());
            }
        } else {
            let pitch = 1 + ((1.0 - (n.size as f64 / max as f64).sqrt()) * 3.0).round() as u16;
            for yy in body.y..body.y + body.height {
                for xx in body.x..body.x + body.width {
                    let ch = if (xx - body.x) % pitch == 0 { "│" } else { " " };
                    if let Some(c) = buf.cell_mut((xx, yy)) {
                        c.set_symbol(ch).set_style(base);
                    }
                }
            }
            if rec_frac > 0.0 {
                let rows = ((rec_frac * body.height as f32).round() as u16).clamp(1, body.height);
                for yy in body.y + body.height - rows..body.y + body.height {
                    hline(buf, body.x, yy, body.width, " ", base.add_modifier(Modifier::REVERSED));
                }
            }
        }
        // Labels: name on the first row, size on the last.
        let solid = n.kind > 0;
        let lab = if solid { base.add_modifier(Modifier::REVERSED) } else { base };
        if body.width >= 4 {
            let mark = if sel { "▶" } else { "" };
            let name = format!("{mark}{}", n.name);
            put(buf, body.x, body.y, &fit(&name, body.width as usize), body.width, if sel { lab.add_modifier(Modifier::BOLD) } else { lab });
            if body.height >= 2 {
                let on_band = !solid && rec_frac > 0.0;
                let st = if solid || on_band { base.add_modifier(Modifier::REVERSED) } else { base };
                put(buf, body.x, body.y + body.height - 1, &fit(&bytes(n.size), body.width as usize), body.width, st);
            }
        }
        if sel && body.width >= 2 && body.height >= 1 {
            // A bright corner marks the selected tile even when it is solid.
            if let Some(c) = buf.cell_mut((body.x + body.width - 1, body.y)) {
                c.set_symbol("◆").set_style(plain().add_modifier(Modifier::BOLD));
            }
        }
    }
}

fn draw_frame(buf: &mut Buffer, a: Rect, name: &str, size: &str, st: Style) {
    if a.width < 2 || a.height < 2 {
        return;
    }
    let (x0, y0, x1, y1) = (a.x, a.y, a.x + a.width - 1, a.y + a.height - 1);
    for x in x0..=x1 {
        for (y, ch) in [(y0, "─"), (y1, "─")] {
            if let Some(c) = buf.cell_mut((x, y)) {
                c.set_symbol(ch).set_style(st);
            }
        }
    }
    for y in y0..=y1 {
        for x in [x0, x1] {
            if let Some(c) = buf.cell_mut((x, y)) {
                c.set_symbol("│").set_style(st);
            }
        }
    }
    for (x, y, ch) in [(x0, y0, "┌"), (x1, y0, "┐"), (x0, y1, "└"), (x1, y1, "┘")] {
        if let Some(c) = buf.cell_mut((x, y)) {
            c.set_symbol(ch).set_style(st);
        }
    }
    let inner = a.width.saturating_sub(4);
    let size_w = cols(&size) as u16;
    if !name.is_empty() {
        let title = fit(name, inner.saturating_sub(size_w + 2) as usize);
        put(buf, x0 + 1, y0, &format!(" {title} "), inner, st.add_modifier(Modifier::BOLD));
    }
    if !size.is_empty() && inner > size_w + 4 {
        put(buf, x1 - size_w - 2, y0, &format!(" {size} "), size_w + 2, st.add_modifier(Modifier::DIM));
    }
}

fn draw_modal(buf: &mut Buffer, area: Rect, m: &Modal, app: &App) {
    let lines: Vec<(String, Style)> = match m {
        Modal::Delete { paths, size } => vec![
            (format!("delete {} {} ({}) permanently?", paths.len(), if paths.len() == 1 { "item" } else { "items" }, bytes(*size)), bold()),
            ("this cannot be undone.".into(), plain()),
            (String::new(), plain()),
            ("y  delete forever      n / esc  cancel".into(), dim()),
        ],
        Modal::EmptyTrash => {
            let what = app.trash.map(|(b, n)| format!(" ({} · {} files)", bytes(b), count(n))).unwrap_or_default();
            vec![
                (format!("empty the trash permanently{what}?"), bold()),
                ("this cannot be undone.".into(), plain()),
                (String::new(), plain()),
                ("y  empty trash      n / esc  cancel".into(), dim()),
            ]
        }
        Modal::OpenPath(s) => vec![
            ("scan a folder".into(), bold()),
            (format!("› {s}▏"), plain()),
            (String::new(), plain()),
            ("enter  open      esc  cancel      ~ is your home".into(), dim()),
        ],
        Modal::Help => vec![
            ("keys".into(), bold()),
            ("tab / shift-tab   next / previous pane".into(), plain()),
            ("enter             open disk, folder or group".into(), plain()),
            ("←↑↓→ / hjkl       move".into(), plain()),
            ("esc / backspace   unselect, then up one folder".into(), plain()),
            ("[ ]  alt-← alt-→  back / forward".into(), plain()),
            ("x / delete        move to trash".into(), plain()),
            ("D / shift-delete  delete permanently (asks)".into(), plain()),
            ("space / a         check row / check all".into(), plain()),
            ("g / f             group by folder / switch list".into(), plain()),
            ("o                 reveal in file manager".into(), plain()),
            ("r / /             rescan / type a folder".into(), plain()),
            ("E                 empty trash (asks)".into(), plain()),
            ("mouse             click, double-click, scroll".into(), plain()),
            ("q                 quit".into(), plain()),
            (String::new(), plain()),
            ("any key to close".into(), dim()),
        ],
    };
    let w = (lines.iter().map(|(l, _)| cols(&l)).max().unwrap_or(10) as u16 + 6).min(area.width - 4);
    let h = (lines.len() as u16 + 4).min(area.height - 2);
    let r = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
    for y in r.y..r.y + r.height {
        hline(buf, r.x, y, r.width, " ", plain());
    }
    draw_frame(buf, r, "", "", plain());
    for (i, (l, st)) in lines.iter().enumerate() {
        let y = r.y + 2 + i as u16;
        if y >= r.y + r.height - 1 {
            break;
        }
        put(buf, r.x + 3, y, &fit(l, (w - 6) as usize), w - 6, *st);
    }
}
