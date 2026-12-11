//! Detection of regenerable developer artifacts (dependency folders, build
//! outputs, caches). A directory classified here is shown as "reclaimable":
//! deleting it loses nothing that a tool cannot rebuild.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Kind {
    pub label: &'static str,
    /// How the content comes back after it is deleted.
    pub regen: &'static str,
}

/// Index 0 means "not an artifact".
pub const KINDS: &[Kind] = &[
    Kind { label: "", regen: "" },
    Kind { label: "node_modules", regen: "npm / pnpm / yarn install" },
    Kind { label: "rust target", regen: "cargo build" },
    Kind { label: "xcode deriveddata", regen: "rebuilt by xcode on next build" },
    Kind { label: "xcode device support", regen: "re-copied when a device connects" },
    Kind { label: "app cache", regen: "apps recreate their caches" },
    Kind { label: "package cache", regen: "re-downloaded on next install" },
    Kind { label: "python env / cache", regen: "pip install / python recreates it" },
    Kind { label: "web build cache", regen: "next dev / vite / turbo rebuild it" },
    Kind { label: "gradle build", regen: "gradle build" },
    Kind { label: "cocoapods", regen: "pod install" },
    Kind { label: "simulator cache", regen: "recreated by xcode" },
];

pub struct Classifier {
    exact: HashMap<PathBuf, u8>,
}

impl Classifier {
    pub fn new() -> Self {
        let mut exact = HashMap::new();
        if let Some(home) = home_dir() {
            let rel: &[(&str, u8)] = &[
                ("Library/Caches", 5),
                (".cache", 5),
                ("Library/Developer/Xcode/DerivedData", 3),
                ("Library/Developer/Xcode/iOS DeviceSupport", 4),
                ("Library/Developer/Xcode/watchOS DeviceSupport", 4),
                ("Library/Developer/CoreSimulator/Caches", 11),
                (".npm", 6),
                (".pnpm-store", 6),
                ("Library/pnpm/store", 6),
                (".cargo/registry", 6),
                (".gradle/caches", 6),
                (".m2/repository", 6),
                ("go/pkg/mod", 6),
                (".bun/install/cache", 6),
                ("AppData/Local/npm-cache", 6),
                ("AppData/Local/Temp", 5),
            ];
            for (p, k) in rel {
                exact.insert(home.join(p), *k);
            }
        }
        Self { exact }
    }

    /// Classify a directory. `name` is its final component.
    pub fn classify(&self, path: &Path, name: &str) -> u8 {
        if let Some(k) = self.exact.get(path) {
            return *k;
        }
        let parent_has = |f: &str| path.parent().map(|p| p.join(f).exists()).unwrap_or(false);
        match name {
            "node_modules" => 1,
            "target" if parent_has("Cargo.toml") => 2,
            "DerivedData" => 3,
            "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | ".tox" => 7,
            ".venv" | "venv" if path.join("pyvenv.cfg").exists() => 7,
            ".next" | ".nuxt" | ".svelte-kit" | ".turbo" | ".parcel-cache" | ".angular" => 8,
            ".gradle" => 9,
            "build" if parent_has("build.gradle") || parent_has("build.gradle.kts") => 9,
            "Pods" if parent_has("Podfile") => 10,
            _ => 0,
        }
    }
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}
