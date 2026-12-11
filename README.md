# Freedom

Cross-platform disk space analyzer written in Rust with [GPUI](https://gpui.rs). It scans a folder or volume in parallel, shows where the space goes as a two-level treemap, and flags regenerable developer artifacts (`node_modules`, Rust `target/`, Xcode DerivedData, package and app caches, Python envs, web build caches, Gradle, CocoaPods) so you can reclaim them.

## Run

```bash
cargo run --release                 # open the app
cargo run --release -- ~/code       # open and scan a folder right away
scripts/bundle-macos.sh             # build target/release/Freedom.app (macOS)
cargo run --release --example bench -- "$HOME"   # scanner benchmark, no UI
```

Linux needs the usual GPUI system libraries (Wayland/X11, xkbcommon, fontconfig). Windows builds with the MSVC toolchain.

## How it works

- `src/scan.rs`: rayon work-stealing walk. Counts allocated bytes on disk (`blocks * 512` on Unix), counts hard links once, does not follow symlinks, and folds files under 1 MB into one group node per folder to keep memory bounded. The result is flattened into an arena with children sorted by size, and reclaimable bytes are rolled up per folder. Live progress (bytes, rebuildable bytes, largest folders so far) is shared through atomics.
- `src/artifacts.rs`: rules for regenerable artifacts.
- `src/model.rs`: queries over the tree (treemap views, largest files, reclaimable list, volumes).
- `src/remove.rs`: move to trash or permanent delete on a background thread, with byte-level progress and a stop button. The window never blocks.
- `src/ui.rs`: the GPUI window. The treemap and the live scan grid are painted on canvases; clicks and hover are hit-tested.

"Move to trash" is the default. "Delete permanently" always asks for a second confirmation.

On macOS, grant Full Disk Access (System Settings > Privacy & Security) to include folders other apps protect; otherwise they are counted as "unreadable".

## Notes

- `gpui_platform` is built with `runtime_shaders` (no Xcode Metal toolchain needed to build) and `font-kit` (without it macOS renders no text).
- The UI font is JetBrains Mono (SIL Open Font License, see `assets/fonts/OFL.txt`).
