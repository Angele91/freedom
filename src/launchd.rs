//! Start at login (macOS): a LaunchAgent that launchd reads at each login.
//! Adding or removing it takes effect at the next login, so it never starts
//! a second copy or stops the running one.

use std::io;
use std::path::{Path, PathBuf};

/// Passed at login: stay in the menu bar, without opening the window.
pub const BACKGROUND: &str = "--background";

pub struct Agent {
    file: PathBuf,
    plist: String,
}

impl Agent {
    /// The agent that starts this executable for the current user.
    pub fn current() -> Option<Self> {
        let home = freedom::artifacts::home_dir()?;
        Some(Self::new(&home, &std::env::current_exe().ok()?))
    }

    fn new(home: &Path, exe: &Path) -> Self {
        let exe = exe.display().to_string().replace('&', "&amp;").replace('<', "&lt;");
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>dev.freedom.app</string>
  <key>AssociatedBundleIdentifiers</key><string>dev.freedom.app</string>
  <key>ProgramArguments</key><array><string>{exe}</string><string>{BACKGROUND}</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#
        );
        Self { file: home.join("Library/LaunchAgents/dev.freedom.app.plist"), plist }
    }

    /// False too when the file starts a copy that was moved: adding it again
    /// points it at this one.
    pub fn installed(&self) -> bool {
        std::fs::read_to_string(&self.file).is_ok_and(|s| s == self.plist)
    }

    pub fn toggle(&self) -> io::Result<()> {
        if self.installed() {
            return std::fs::remove_file(&self.file);
        }
        std::fs::create_dir_all(self.file.parent().expect("agents folder"))?;
        std::fs::write(&self.file, &self.plist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_adds_a_valid_agent_and_removes_it() {
        let home = std::env::temp_dir().join(format!("freedom-launchd-{}", std::process::id()));
        let a = Agent::new(&home, Path::new("/Apps/A & <B>/freedom"));
        assert!(!a.installed());
        a.toggle().unwrap();
        assert!(a.installed());
        let read = |key: &str| {
            let out = std::process::Command::new("plutil").args(["-extract", key, "raw"]).arg(&a.file).output().unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        assert_eq!(read("ProgramArguments.0"), "/Apps/A & <B>/freedom");
        assert_eq!(read("ProgramArguments.1"), BACKGROUND);
        assert_eq!(read("RunAtLoad"), "true");
        // A copy somewhere else is not the one installed, and takes over.
        let moved = Agent::new(&home, Path::new("/Apps/freedom"));
        assert!(!moved.installed());
        moved.toggle().unwrap();
        assert!(moved.installed() && !a.installed());
        moved.toggle().unwrap();
        assert!(!moved.file.exists());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
