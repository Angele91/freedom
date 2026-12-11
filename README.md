# Freedom

Cross-platform disk space analyzer (Tauri 2 + Rust + Svelte). It scans a folder or volume in parallel, shows where the space goes as a two-level treemap, and flags regenerable developer artifacts (`node_modules`, Rust `target/`, Xcode DerivedData, package and app caches, Python envs, web build caches, Gradle, CocoaPods) so you can reclaim them.

## Run

```bash
npm install
npm run tauri dev      # desktop app
npm run dev            # browser preview on synthetic data (no Tauri)
npm run tauri build    # release bundle
```

Benchmark the scanner without the UI:

```bash
cd src-tauri && cargo run --release --example bench -- "$HOME"
```

## How it works

- `src-tauri/src/scan.rs`: rayon work-stealing walk, allocated size on disk (`blocks * 512` on Unix), hard links counted once, symlinks not followed. Files under 1 MB are folded into one group node per folder to keep memory bounded. The result is flattened into an arena with children sorted by size.
- `src-tauri/src/artifacts.rs`: rules for regenerable artifacts.
- `src-tauri/src/lib.rs`: Tauri commands (scan with live progress events, views, largest files, reclaimable list, reveal, move to trash, permanent delete).
- `src/`: SvelteKit (static, SPA) UI.

Removal: "move to trash" is the default. "Delete permanently" always asks for a second confirmation.

On macOS, grant Full Disk Access (System Settings > Privacy & Security) to include protected folders. Unreadable folders are counted and shown.
