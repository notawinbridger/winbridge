//! Where WinBridge keeps its files (XDG base directories, per user).
//!
//! `WINBRIDGE_HOME` puts everything under one directory (used by tests and
//! for portable setups).

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Paths {
    /// `~/.config/winbridge`: user settings and compatibility profiles.
    pub config: PathBuf,
    /// `~/.local/share/winbridge`: app database, prefixes, downloaded runtimes.
    pub data: PathBuf,
    /// `~/.local/state/winbridge`: logs and run history.
    pub state: PathBuf,
    /// `~/.cache/winbridge`: downloads in progress.
    pub cache: PathBuf,
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if PathBuf::from(&v).is_absolute() => PathBuf::from(v),
        _ => home().join(fallback),
    }
}

/// `WINBRIDGE_HOME`, made absolute once: a relative root would be stored in apps.json and
/// handed to Wine, which runs in another directory. `absolute("")` fails, so empty is ignored.
fn portable_root(v: Option<std::ffi::OsString>) -> Option<PathBuf> {
    std::path::absolute(v?).ok()
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/nonexistent"))
}

impl Paths {
    pub fn detect() -> Paths {
        if let Some(r) = portable_root(std::env::var_os("WINBRIDGE_HOME")) {
            return Paths { config: r.join("config"), data: r.join("data"), state: r.join("state"), cache: r.join("cache") };
        }
        Paths {
            config: xdg("XDG_CONFIG_HOME", ".config").join("winbridge"),
            data: xdg("XDG_DATA_HOME", ".local/share").join("winbridge"),
            state: xdg("XDG_STATE_HOME", ".local/state").join("winbridge"),
            cache: xdg("XDG_CACHE_HOME", ".cache").join("winbridge"),
        }
    }
    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.json")
    }
    pub fn profiles_dir(&self) -> PathBuf {
        self.config.join("profiles")
    }
    pub fn apps_file(&self) -> PathBuf {
        self.data.join("apps.json")
    }
    pub fn prefixes(&self) -> PathBuf {
        self.data.join("prefixes")
    }
    pub fn runtimes(&self) -> PathBuf {
        self.data.join("runtimes")
    }
    pub fn logs(&self) -> PathBuf {
        self.state.join("logs")
    }
    pub fn history_file(&self) -> PathBuf {
        self.state.join("history.jsonl")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winbridge_home_is_made_absolute() {
        let r = portable_root(Some("rel/wb".into())).unwrap();
        assert!(r.is_absolute() && r.ends_with("rel/wb"), "{}", r.display());
        assert_eq!(portable_root(Some("/x".into())), Some(PathBuf::from("/x")));
        assert_eq!(portable_root(Some("".into())), None);
        assert_eq!(portable_root(None), None);
    }
}
