<p align="center">
  <img src="docs/icon.png" width="128" alt="Freedom icon">
</p>

<h1 align="center">freedom</h1>

<p align="center">
  Find what fills the disk. Reclaim what your tools can rebuild.<br>
  A fast disk space analyzer for developers, written in Rust with <a href="https://gpui.rs">GPUI</a>.
</p>

<p align="center">
  <img src="docs/screenshot.png" alt="Freedom showing a treemap of a home folder, with rebuildable folders in solid white and a nested list of what can be reclaimed" width="900">
</p>

## What it does

- **Scans fast.** A parallel walk in Rust (rayon work stealing) reads about 10 million files in roughly 70 seconds on a laptop SSD, and the map fills in live while it runs.
- **Shows where the space goes.** A two-level treemap: denser bars mean larger, double-click to go deeper, ← → to go back and forward.
- **Knows what is safe to delete.** Folders that a tool can rebuild are drawn in solid white and listed on the right: `node_modules`, Rust `target/`, Xcode DerivedData and device support, package caches (npm, pnpm, cargo, gradle, maven, go, bun), app caches, Python envs and caches, web build caches (`.next`, `.svelte-kit`, `.turbo`, …), Gradle builds and CocoaPods.
- **Remembers.** Every scan is saved as an index. Opening a folder again is instant, then only the folders that changed are read again, and a file watcher keeps it current while the app is open.
- **Deletes safely.** Move to trash is the default (Supr or ⌘⌫, or the right-click menu). Permanent delete always asks first (⇧Supr). Removal runs in the background with progress and a stop button. There is also an "empty trash" button.
- **Warns you before the disk fills up.** A system notification lists what can be rebuilt when free space runs low.

## Install

Requirements: Rust (stable). On Linux, the usual GPUI system libraries (Wayland or X11, xkbcommon, fontconfig, Vulkan).

```bash
git clone https://github.com/Angele91/freedom
cd freedom
cargo run --release            # open the app
cargo run --release -- ~/code  # open and scan a folder right away
```

In a terminal, with the same layout (disks, treemap, nested list) and the same engine:

```bash
cargo run --release --bin freedom-tui            # pick a disk
cargo run --release --bin freedom-tui -- ~/code  # open a folder right away
```

Keys in the terminal: `tab` switches pane, arrows (or `hjkl`) move, `enter` opens, `esc` goes up, `[` `]` back and forward, `space` checks a row, `x` moves to the trash, `D` deletes permanently (asks first), `g` toggles grouping, `f` switches between reclaimable and largest files, `/` types a folder, `E` empties the trash, `?` lists every key. The mouse works too: click, double-click, scroll. Under 118 columns the map shares the screen with one side pane; `tab` brings up the other.

macOS app bundle:

```bash
scripts/bundle-macos.sh        # builds target/release/Freedom.app
```

On macOS, grant **Full Disk Access** (System Settings › Privacy & Security) once, so the app can read folders other apps protect. The app shows a button that opens the right settings pane.

The menu bar icon shows and hides the window. Right-click it and check **Start at login** to add Freedom to launchd (`~/Library/LaunchAgents/dev.freedom.app.plist`): from the next login it starts in the menu bar, without a window. Uncheck it to remove the file.

## Keys

| key | action |
| --- | --- |
| click / double-click | select / open a block |
| esc, ⌫ | go up one folder |
| ⌘[ ⌘] or ⌘← ⌘→ | back / forward |
| Supr, ⌘⌫ | move the selection to the trash |
| ⇧Supr, ⌘⌥⌫ | delete the selection permanently (asks first) |
| right click | menu: open, reveal, trash, delete |

## How it works

The app runs as two processes. The window (`src/ui.rs`, GPUI) or the terminal UI (`src/bin/freedom-tui`, ratatui) never does disk work: it sends requests and applies replies and events as they arrive, so it never blocks. The engine (`freedom --engine`, `src/engine.rs`) owns the scanned tree and does the scanning, indexing, watching and deleting. They talk over JSON lines on the engine's stdin and stdout (`src/proto.rs`). If the engine stops, the window starts a new one.

| file | role |
| --- | --- |
| `src/scan.rs` | parallel scan, allocated size on disk, hard links counted once, incremental refresh by folder mtime |
| `src/artifacts.rs` | rules for rebuildable folders |
| `src/index.rs` | saved index in the cache folder |
| `src/watch.rs` | file watcher (FSEvents, inotify, ReadDirectoryChanges) |
| `src/remove.rs`, `src/trashcan.rs` | trash, permanent delete, emptying the trash |
| `src/model.rs` | queries: treemap views, largest files, rebuildable folders |

Benchmark the scanner without the UI:

```bash
cargo run --release --example bench -- "$HOME"
```

## License

MIT. The bundled JetBrains Mono font is under the SIL Open Font License (`assets/fonts/OFL.txt`).
