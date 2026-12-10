//! Shared by the test files that run programs.
//!
//! Every run of the built binary, directly or through a shell, goes through
//! [`Sandbox::command`]. It gives the program a fresh home folder, agent CLI
//! config folder, config folder and state folder under the system temp
//! folder, so a test can never read or write the real ones.

#![allow(dead_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const BIN: &str = env!("CARGO_BIN_EXE_agentradar");

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn fixture_bytes(relative: &str) -> Vec<u8> {
    let path = fixtures().join(relative);
    fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// A fresh empty directory under the system temp folder, with symlinks in
/// its path resolved (on macOS the temp folder sits behind `/var`).
pub fn scratch(label: &str) -> PathBuf {
    // Tests run in parallel and the clock may tick only every microsecond,
    // so the time alone can give two tests the same folder.
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "agentradar-run-{label}-{}-{nanos}-{count}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(&dir).unwrap()
}

/// A per-test home, config and state folder.
pub struct Sandbox {
    pub root: PathBuf,
    /// `HOME`.
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`, which is `<home>/.claude`.
    pub config: PathBuf,
    /// `XDG_STATE_HOME`, which is `<home>/.local/state`.
    pub state_home: PathBuf,
    /// `XDG_CONFIG_HOME`, which is `<home>/.config`.
    pub config_home: PathBuf,
}

impl Sandbox {
    pub fn new(label: &str) -> Self {
        let root = scratch(label);
        let home = root.join("home");
        let config = home.join(".claude");
        let state_home = home.join(".local").join("state");
        let config_home = home.join(".config");
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(&state_home).unwrap();
        fs::create_dir_all(&config_home).unwrap();
        Self {
            root,
            home,
            config,
            state_home,
            config_home,
        }
    }

    /// The one way tests start a program. The environment is cleared and
    /// rebuilt: only `PATH` is kept, and `HOME`, `CLAUDE_CONFIG_DIR`,
    /// `XDG_STATE_HOME` and `XDG_CONFIG_HOME` point into this sandbox.
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("CLAUDE_CONFIG_DIR", &self.config)
            .env("XDG_STATE_HOME", &self.state_home)
            .env("XDG_CONFIG_HOME", &self.config_home)
            .env("LC_ALL", "C")
            .current_dir(&self.root);
        command
    }

    /// The built agentradar binary, sandboxed.
    pub fn agentradar(&self) -> Command {
        self.command(BIN)
    }

    /// The agent CLI's user settings file inside the sandbox.
    pub fn settings(&self) -> PathBuf {
        self.config.join("settings.json")
    }

    /// agentradar's state folder inside the sandbox.
    pub fn state(&self) -> PathBuf {
        self.state_home.join("agentradar")
    }

    /// agentradar's config file inside the sandbox.
    pub fn config_file(&self) -> PathBuf {
        self.config_home.join("agentradar").join("config.toml")
    }

    /// Where captured payloads land inside the sandbox.
    pub fn status(&self) -> PathBuf {
        self.state().join("status")
    }

    pub fn remove(self) {
        let _ = make_writable(&self.root);
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Undo read-only modes a test set, so the folder can be removed.
fn make_writable(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for entry in fs::read_dir(dir)?.flatten() {
        let meta = entry.path().symlink_metadata()?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let mode = meta.permissions().mode();
        fs::set_permissions(entry.path(), fs::Permissions::from_mode(mode | 0o700))?;
        if meta.is_dir() {
            make_writable(&entry.path())?;
        }
    }
    Ok(())
}
