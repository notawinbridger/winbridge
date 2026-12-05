//! Global settings, compatibility profiles and the application database.

use crate::paths::Paths;
use crate::util::{bail, read_json, write_json, Ctx, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Runtime ID used when an app has none set. `None` = choose automatically.
    pub default_runtime: Option<String>,
    /// New prefixes get no `Z:` drive and no symlinks into `$HOME`.
    pub sandbox: bool,
    /// Value for `WINEDEBUG` (Wine's debug channels).
    pub wine_debug: String,
    /// Prefer a Proton runtime for Direct3D programs when one is installed.
    pub prefer_proton_for_games: bool,
    /// Wait for every process in the prefix to exit (`wineserver -w`) after a run.
    pub wait_for_prefix: bool,
    /// `none` or `bwrap` (bubblewrap namespace confinement).
    pub isolation: String,
    /// Network access for confined programs (only enforced with `bwrap`).
    pub network: bool,
    /// Look of Windows programs: `windows11` or `wine` (see `prefix::THEMES`).
    pub theme: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            default_runtime: None,
            sandbox: true,
            wine_debug: "-all".into(),
            prefer_proton_for_games: true,
            wait_for_prefix: true,
            isolation: "none".into(),
            network: true,
            theme: "windows11".into(),
        }
    }
}

impl Config {
    pub fn load(p: &Paths) -> Result<Config> {
        let c: Config = read_json(&p.config_file())?;
        // Launch confines only on the exact string "bwrap"; a hand-edited typo must not run unconfined.
        if !ISOLATION_MODES.contains(&c.isolation.as_str()) {
            return bail(format!("{}: invalid isolation '{}' (use none or bwrap)", p.config_file().display(), c.isolation));
        }
        Ok(c)
    }
    /// Without the isolation check: `configure --global` must still be able to show and fix a
    /// bad value. It saves only valid configs.
    pub fn load_unchecked(p: &Paths) -> Result<Config> {
        read_json(&p.config_file())
    }
    pub fn save(&self, p: &Paths) -> Result<()> {
        if !ISOLATION_MODES.contains(&self.isolation.as_str()) {
            return bail(format!("invalid isolation '{}' (set it with: winbridge configure --global --isolation none|bwrap)", self.isolation));
        }
        if !crate::prefix::THEMES.contains(&self.theme.as_str()) {
            return bail(format!("invalid theme '{}' (set it with: winbridge configure --global --theme windows11|wine)", self.theme));
        }
        write_json(&p.config_file(), self)
    }
}

/// Per-program settings, also used as the shape of compatibility profiles.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub runtime: Option<String>,
    pub env: BTreeMap<String, String>,
    /// DLL name (no `.dll`) -> Wine load order: `n`, `b`, `n,b`, `b,n` or `` (disabled).
    pub dll_overrides: BTreeMap<String, String>,
    pub args: Vec<String>,
    pub sandbox: Option<bool>,
    /// `none` or `bwrap`; `None` = global setting.
    pub isolation: Option<String>,
    /// `None` = global setting. Only enforced with `bwrap` isolation.
    pub network: Option<bool>,
    /// Pass game controllers into the bwrap sandbox (unconfined runs always see them).
    pub controllers: Option<bool>,
}

/// A compatibility profile from `~/.config/winbridge/profiles/*.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    /// Match on the executable file name (case-insensitive) ...
    pub exe_name: Option<String>,
    /// ... or on its exact SHA-256.
    pub sha256: Option<String>,
    pub settings: Settings,
    pub notes: String,
}

impl Profile {
    pub fn matches(&self, exe: &Path, sha256: &str) -> bool {
        let by_name = self.exe_name.as_deref().is_some_and(|n| {
            exe.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(n))
        });
        let by_hash = self.sha256.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(sha256));
        by_name || by_hash
    }
}

pub fn load_profiles(p: &Paths) -> Result<Vec<(PathBuf, Profile)>> {
    let dir = p.profiles_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else { return Ok(Vec::new()) };
    let mut files: Vec<PathBuf> =
        rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let prof: Profile = read_json(&f)?;
        validate_settings(&prof.settings).ctx(|| format!("profile {}", f.display()))?;
        out.push((f, prof));
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum AppKind {
    Application,
    Installer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
    /// Absolute host path of the program to start.
    pub exe: PathBuf,
    /// Directory owned by WinBridge: `<data>/prefixes/<id>`. The Wine prefix is `<prefix>/pfx`.
    pub prefix: PathBuf,
    pub kind: AppKind,
    pub arch: String,
    pub settings: Settings,
    /// Installer this app came from, if any.
    pub installed_from: Option<PathBuf>,
    pub created: u64,
    pub last_run: Option<u64>,
}

impl App {
    pub fn wineprefix(&self) -> PathBuf {
        self.prefix.join("pfx")
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct AppDb {
    pub apps: Vec<App>,
}

impl AppDb {
    pub fn load(p: &Paths) -> Result<AppDb> {
        read_json(&p.apps_file())
    }
    pub fn save(&self, p: &Paths) -> Result<()> {
        write_json(&p.apps_file(), self)
    }
    /// Load, modify and save under an exclusive lock, so concurrent winbridge
    /// processes (two launches, GUI + CLI) never lose each other's changes.
    pub fn update<T>(p: &Paths, f: impl FnOnce(&mut AppDb) -> Result<T>) -> Result<T> {
        std::fs::create_dir_all(&p.data).ctx(|| format!("creating {}", p.data.display()))?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(p.data.join("apps.lock"))
            .ctx(|| "opening apps.lock")?;
        lock.lock().ctx(|| "locking apps.lock")?;
        let mut db = AppDb::load(p)?;
        let out = f(&mut db)?;
        db.save(p)?;
        Ok(out)
    }
    /// Other applications that use the same prefix directory.
    pub fn sharing_prefix<'a>(&'a self, app: &'a App) -> impl Iterator<Item = &'a App> + 'a {
        self.apps.iter().filter(move |a| a.id != app.id && a.prefix == app.prefix)
    }
    pub fn get(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.id == id)
    }
    pub fn get_mut(&mut self, id: &str) -> Option<&mut App> {
        self.apps.iter_mut().find(|a| a.id == id)
    }
    pub fn by_exe(&self, exe: &Path) -> Option<&App> {
        self.apps.iter().find(|a| a.exe == exe)
    }
    /// Find by ID, or by exact name (case-insensitive) when unambiguous.
    pub fn find(&self, key: &str) -> Result<&App> {
        if let Some(a) = self.get(key) {
            return Ok(a);
        }
        let hits: Vec<&App> = self.apps.iter().filter(|a| a.name.eq_ignore_ascii_case(key)).collect();
        match hits.as_slice() {
            [one] => Ok(one),
            [] => bail(format!("no application '{key}' (see `winbridge list`)")),
            _ => bail(format!("'{key}' matches several applications; use the ID from `winbridge list`")),
        }
    }
    pub fn upsert(&mut self, app: App) {
        match self.get_mut(&app.id) {
            Some(slot) => *slot = app,
            None => self.apps.push(app),
        }
    }
}

/// Stable ID from the program's absolute path: `<slug>-<8 hex>`.
pub fn app_id(exe: &Path) -> String {
    let stem = exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let h = crate::util::sha256_bytes(exe.as_os_str().as_encoded_bytes());
    format!("{}-{}", crate::util::slug(&stem), &h[..8])
}

const LOAD_ORDERS: [&str; 5] = ["n", "b", "n,b", "b,n", ""];

/// Reject values that would corrupt `WINEDLLOVERRIDES` or the environment.
pub const ISOLATION_MODES: [&str; 2] = ["none", "bwrap"];

pub fn validate_settings(s: &Settings) -> Result<()> {
    if let Some(i) = &s.isolation {
        if !ISOLATION_MODES.contains(&i.as_str()) {
            return bail(format!("invalid isolation '{i}' (use none or bwrap)"));
        }
    }
    for (dll, mode) in &s.dll_overrides {
        if dll.is_empty() || !dll.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
            return bail(format!("invalid DLL name '{dll}' in overrides"));
        }
        if !LOAD_ORDERS.contains(&mode.as_str()) {
            return bail(format!("invalid load order '{mode}' for {dll} (use n, b, n,b, b,n or empty to disable)"));
        }
    }
    for k in s.env.keys() {
        if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || k.starts_with(|c: char| c.is_ascii_digit()) {
            return bail(format!("invalid environment variable name '{k}'"));
        }
    }
    Ok(())
}

/// Build Wine's `WINEDLLOVERRIDES` string, e.g. `d3d9=n,b;winemenubuilder.exe=`.
pub fn dll_override_string(map: &BTreeMap<String, String>) -> String {
    map.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(";")
}

/// Merge settings: fields set in `over` win; maps are merged key by key.
pub fn merge(base: &Settings, over: &Settings) -> Settings {
    let mut s = base.clone();
    if over.runtime.is_some() {
        s.runtime = over.runtime.clone();
    }
    s.env.extend(over.env.clone());
    s.dll_overrides.extend(over.dll_overrides.clone());
    if !over.args.is_empty() {
        s.args = over.args.clone();
    }
    if over.sandbox.is_some() {
        s.sandbox = over.sandbox;
    }
    if over.isolation.is_some() {
        s.isolation = over.isolation.clone();
    }
    if over.network.is_some() {
        s.network = over.network;
    }
    if over.controllers.is_some() {
        s.controllers = over.controllers;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_string_and_validation() {
        let mut s = Settings::default();
        s.dll_overrides.insert("d3d9".into(), "n,b".into());
        s.dll_overrides.insert("winemenubuilder.exe".into(), "".into());
        assert!(validate_settings(&s).is_ok());
        assert_eq!(dll_override_string(&s.dll_overrides), "d3d9=n,b;winemenubuilder.exe=");
        s.dll_overrides.insert("evil;x".into(), "n".into());
        assert!(validate_settings(&s).is_err());
        let mut s = Settings::default();
        s.env.insert("LD_PRELOAD=x".into(), "1".into());
        assert!(validate_settings(&s).is_err());
    }

    #[test]
    fn merge_prefers_override() {
        let mut a = Settings { runtime: Some("wine".into()), ..Default::default() };
        a.env.insert("A".into(), "1".into());
        let mut b = Settings { sandbox: Some(false), ..Default::default() };
        b.env.insert("A".into(), "2".into());
        let m = merge(&a, &b);
        assert_eq!(m.runtime.as_deref(), Some("wine"));
        assert_eq!(m.env["A"], "2");
        assert_eq!(m.sandbox, Some(false));
    }

    #[test]
    fn ids_are_stable_and_safe() {
        let id = app_id(Path::new("/home/u/Games/Some Game.exe"));
        assert_eq!(id, app_id(Path::new("/home/u/Games/Some Game.exe")));
        assert!(id.starts_with("some-game-"));
        assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    }

    #[test]
    fn config_load_rejects_unknown_isolation() {
        let r = std::env::temp_dir().join(format!("wb-cfg-{}", std::process::id()));
        let p = Paths { config: r.join("c"), data: r.join("d"), state: r.join("s"), cache: r.join("k") };
        std::fs::create_dir_all(&p.config).unwrap();
        std::fs::write(p.config_file(), r#"{"isolation": "Bwrap"}"#).unwrap();
        assert!(Config::load(&p).unwrap_err().to_string().contains("invalid isolation 'Bwrap'"));
        // ...but it can still be read and fixed, and is never saved while invalid.
        let mut c = Config::load_unchecked(&p).unwrap();
        assert!(c.save(&p).is_err());
        c.isolation = "none".into();
        c.save(&p).unwrap();
        assert_eq!(Config::load(&p).unwrap().isolation, "none");
        std::fs::write(p.config_file(), r#"{"isolation": "bwrap"}"#).unwrap();
        assert_eq!(Config::load(&p).unwrap().isolation, "bwrap");
        std::fs::remove_dir_all(r).unwrap();
    }

    #[test]
    fn profile_matching() {
        let p = Profile { exe_name: Some("Game.EXE".into()), ..Default::default() };
        assert!(p.matches(Path::new("/x/game.exe"), "ab"));
        assert!(!p.matches(Path::new("/x/other.exe"), "ab"));
        let p = Profile { sha256: Some("AB".into()), ..Default::default() };
        assert!(p.matches(Path::new("/x/other.exe"), "ab"));
    }
}
