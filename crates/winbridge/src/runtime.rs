//! Compatibility runtimes (Wine, Proton): discovery and selection.

use crate::config::Config;
use crate::paths::{home, Paths};
use crate::util::{bail, slug, which, Result};
use serde::Serialize;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::Command;
use winbridge_pe::{Arch, PeInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Wine,
    Proton,
}

#[derive(Debug, Clone, Serialize)]
pub struct Runtime {
    pub id: String,
    pub kind: Kind,
    pub version: String,
    /// Where it was found: `system`, `steam` or `winbridge`.
    pub source: String,
    pub root: PathBuf,
    pub wine: PathBuf,
    pub wineserver: PathBuf,
    /// The `proton` launcher script (Proton only).
    pub proton: Option<PathBuf>,
    /// Directories holding Wine's built-in PE DLLs, per Windows arch.
    pub builtin_dirs: Vec<(String, PathBuf)>,
    /// Windows architectures this runtime can execute.
    pub arches: Vec<String>,
}

impl Runtime {
    pub fn supports(&self, arch: Arch) -> bool {
        let want = match arch {
            // ARM64X images carry x86-64 (ARM64EC) code, so an x86-64 runtime can run them.
            Arch::Arm64X => return self.arches.iter().any(|a| a == "x86-64" || a == "arm64"),
            a => a.as_str(),
        };
        self.arches.iter().any(|a| a == want)
    }

    pub fn builtin_dir(&self, arch: &str) -> Option<&Path> {
        self.builtin_dirs.iter().find(|(a, _)| a == arch).map(|(_, p)| p.as_path())
    }
}

/// Map Wine's `<cpu>-windows` directories to the arch names WinBridge uses.
fn scan_lib_dirs(libs: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for lib in libs {
        for (dir, arch) in [("x86_64-windows", "x86-64"), ("i386-windows", "x86"), ("aarch64-windows", "arm64")] {
            let p = lib.join(dir);
            if p.is_dir() && !out.iter().any(|(a, _): &(String, PathBuf)| a == arch) {
                out.push((arch.to_string(), p));
            }
        }
    }
    out
}

fn wine_version(wine: &Path) -> String {
    Command::new(wine)
        .arg("--version")
        .env("WINEDEBUG", "-all")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().trim_start_matches("wine-").to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn wine_from_bin(wine: PathBuf, source: &str) -> Option<Runtime> {
    let wine = wine.canonicalize().ok()?;
    let bin = wine.parent()?;
    let prefix = bin.parent()?;
    let libs: Vec<PathBuf> = ["lib/wine", "lib64/wine", "lib32/wine", "lib/x86_64-linux-gnu/wine", "lib/i386-linux-gnu/wine"]
        .iter()
        .map(|l| prefix.join(l))
        .collect();
    let builtin_dirs = scan_lib_dirs(&libs);
    if builtin_dirs.is_empty() {
        return None;
    }
    let version = wine_version(&wine);
    let id = if source == "system" { "wine-system".to_string() } else { format!("wine-{}", slug(&version)) };
    Some(Runtime {
        id,
        kind: Kind::Wine,
        version,
        source: source.into(),
        root: prefix.to_path_buf(),
        wineserver: bin.join("wineserver"),
        wine,
        proton: None,
        arches: builtin_dirs.iter().map(|(a, _)| a.clone()).collect(),
        builtin_dirs,
    })
}

fn proton_at(dir: &Path, source: &str) -> Option<Runtime> {
    let script = dir.join("proton");
    if !script.is_file() {
        return None;
    }
    let dist = ["files", "dist"].iter().map(|d| dir.join(d)).find(|d| d.join("bin/wine").exists())?;
    let builtin_dirs = scan_lib_dirs(&[dist.join("lib/wine"), dist.join("lib64/wine")]);
    // The `version` file reads "<timestamp> <name>", e.g. "1729000000 proton-9.0-3".
    let name = dir.file_name()?.to_string_lossy().into_owned();
    let version = std::fs::read_to_string(dir.join("version"))
        .ok()
        .and_then(|v| v.split_whitespace().nth(1).map(str::to_string))
        .unwrap_or_else(|| name.clone());
    Some(Runtime {
        id: format!("proton-{}", slug(&name).trim_start_matches("proton-")),
        kind: Kind::Proton,
        version,
        source: source.into(),
        root: dir.to_path_buf(),
        wine: dist.join("bin/wine"),
        wineserver: dist.join("bin/wineserver"),
        proton: Some(script),
        arches: builtin_dirs.iter().map(|(a, _)| a.clone()).collect(),
        builtin_dirs,
    })
}

/// Steam installation roots (native Steam only; Flatpak Steam's Proton cannot run outside its sandbox).
pub fn steam_roots() -> Vec<PathBuf> {
    let h = home();
    let mut out: Vec<PathBuf> = Vec::new();
    for c in [h.join(".local/share/Steam"), h.join(".steam/root"), h.join(".steam/steam")] {
        if let Ok(c) = c.canonicalize() {
            if c.join("steamapps").is_dir() && !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

/// Library paths from `steamapps/libraryfolders.vdf` (lines like `"path"  "/mnt/games/Steam"`).
fn steam_libraries(root: &Path) -> Vec<PathBuf> {
    let mut libs = vec![root.to_path_buf()];
    if let Ok(vdf) = std::fs::read_to_string(root.join("steamapps/libraryfolders.vdf")) {
        for line in vdf.lines() {
            let parts: Vec<&str> = line.split('"').collect();
            // ["\t\t", "path", "\t\t", "/value", ""]
            if parts.len() >= 4 && parts[1] == "path" {
                let p = PathBuf::from(parts[3].replace("\\\\", "\\"));
                if !libs.contains(&p) {
                    libs.push(p);
                }
            }
        }
    }
    libs
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

pub fn discover(paths: &Paths) -> Vec<Runtime> {
    let mut found: Vec<Runtime> = Vec::new();
    if let Some(w) = which("wine").and_then(|w| wine_from_bin(w, "system")) {
        found.push(w);
    }
    for d in subdirs(&paths.runtimes()) {
        let rt = proton_at(&d, "winbridge").or_else(|| wine_from_bin(d.join("bin/wine"), "winbridge"));
        found.extend(rt);
    }
    for root in steam_roots() {
        for d in subdirs(&root.join("compatibilitytools.d")) {
            found.extend(proton_at(&d, "steam"));
        }
        for lib in steam_libraries(&root) {
            for d in subdirs(&lib.join("steamapps/common")) {
                if d.file_name().is_some_and(|n| n.to_string_lossy().starts_with("Proton")) {
                    found.extend(proton_at(&d, "steam"));
                }
            }
        }
    }
    // Same tool installed twice (e.g. via two Steam root symlinks): keep the first.
    let mut seen = std::collections::HashSet::new();
    found.retain(|r| seen.insert(r.id.clone()));
    found
}

/// Natural ordering so `proton-10` sorts after `proton-9`.
pub fn version_cmp(a: &str, b: &str) -> Ordering {
    fn parts(s: &str) -> Vec<(bool, String)> {
        let mut v: Vec<(bool, String)> = Vec::new();
        for c in s.chars() {
            let d = c.is_ascii_digit();
            match v.last_mut() {
                Some((ld, buf)) if *ld == d => buf.push(c),
                _ => v.push((d, c.to_string())),
            }
        }
        v
    }
    for (x, y) in parts(a).iter().zip(parts(b).iter()) {
        let o = match (x.0, y.0) {
            (true, true) => {
                let (xs, ys) = (x.1.trim_start_matches('0'), y.1.trim_start_matches('0'));
                xs.len().cmp(&ys.len()).then_with(|| xs.cmp(ys))
            }
            _ => x.1.cmp(&y.1),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    parts(a).len().cmp(&parts(b).len())
}

/// Imports that mark a program as a Direct3D game (where Proton's DXVK/VKD3D helps).
const GAME_DLLS: [&str; 7] = ["d3d9.dll", "d3d10.dll", "d3d10_1.dll", "d3d11.dll", "d3d12.dll", "dxgi.dll", "d3d8.dll"];

pub fn is_game_like(pe: &PeInfo) -> bool {
    pe.imports.iter().chain(&pe.delay_imports).any(|d| GAME_DLLS.contains(&d.to_ascii_lowercase().as_str()))
}

#[derive(Debug, Clone, Serialize)]
pub struct Selection {
    pub runtime: Runtime,
    pub reason: String,
}

/// Choose a runtime: app setting > global default > automatic choice.
pub fn select(runtimes: &[Runtime], requested: Option<&str>, cfg: &Config, pe: &PeInfo, installer: bool) -> Result<Selection> {
    let ids = || runtimes.iter().map(|r| r.id.as_str()).collect::<Vec<_>>().join(", ");
    let pick = |id: &str, why: &str| -> Result<Selection> {
        let Some(rt) = runtimes.iter().find(|r| r.id == id) else {
            return bail(format!("runtime '{id}' ({why}) is not installed; available: {}", ids()));
        };
        if !rt.supports(pe.arch) {
            return bail(format!("runtime '{id}' ({why}) cannot run {} programs (supports {})", pe.arch.as_str(), rt.arches.join(", ")));
        }
        Ok(Selection { runtime: rt.clone(), reason: why.to_string() })
    };
    if let Some(id) = requested {
        return pick(id, "set for this application");
    }
    if let Some(id) = cfg.default_runtime.as_deref() {
        return pick(id, "global default");
    }
    let able: Vec<&Runtime> = runtimes.iter().filter(|r| r.supports(pe.arch)).collect();
    if able.is_empty() {
        if runtimes.is_empty() {
            return bail("no Wine or Proton runtime found. Install Wine (`sudo pacman -S wine`) or Proton via Steam, or run `winbridge update --install-proton-ge`");
        }
        return bail(format!(
            "no installed runtime can run {} programs (host is {}); found: {}",
            pe.arch.as_str(),
            std::env::consts::ARCH,
            ids()
        ));
    }
    let newest = |kind: Kind| -> Option<&Runtime> {
        able.iter().copied().filter(|r| r.kind == kind).max_by(|a, b| version_cmp(&a.version, &b.version))
    };
    if !installer && cfg.prefer_proton_for_games && is_game_like(pe) {
        if let Some(rt) = newest(Kind::Proton) {
            return Ok(Selection { runtime: rt.clone(), reason: "Direct3D program; newest Proton (DXVK/VKD3D)".into() });
        }
    }
    if let Some(rt) = able.iter().find(|r| r.id == "wine-system") {
        return Ok(Selection { runtime: (*rt).clone(), reason: "system Wine".into() });
    }
    let rt = newest(Kind::Wine).or_else(|| newest(Kind::Proton)).unwrap_or(able[0]);
    Ok(Selection { runtime: rt.clone(), reason: "newest runtime that supports this architecture".into() })
}

/// Shared libraries the runtime's Linux-side modules need but the system lacks:
/// (module, missing library). Older Wine builds can depend on library versions
/// a current system no longer ships. Uses `ldd`, so only call it on runtimes
/// that are trusted (system packages or signature-verified downloads).
pub fn missing_libraries(rt: &Runtime) -> Vec<(String, String)> {
    let mut files = vec![rt.wine.clone()];
    for (_, dir) in &rt.builtin_dirs {
        if let Some(unix) = dir.parent().map(|p| p.join("x86_64-unix")) {
            if let Ok(rd) = std::fs::read_dir(&unix) {
                files.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "so")));
            }
        }
    }
    files.sort();
    files.dedup();
    // Runtimes that bundle libraries (Proton: files/lib/x86_64-linux-gnu) put them on
    // LD_LIBRARY_PATH when they start; check with the same path.
    let mut libdirs: Vec<PathBuf> = Vec::new();
    for (_, dir) in &rt.builtin_dirs {
        if let Some(lib) = dir.parent().and_then(Path::parent) {
            for d in [lib.to_path_buf(), lib.join("x86_64-linux-gnu")] {
                if d.is_dir() && !d.starts_with("/usr") && !libdirs.contains(&d) {
                    libdirs.push(d);
                }
            }
        }
    }
    let ld_path = std::env::join_paths(&libdirs).unwrap_or_default();
    let mut out = Vec::new();
    for f in files {
        let mut cmd = Command::new("ldd");
        if !libdirs.is_empty() {
            cmd.env("LD_LIBRARY_PATH", &ld_path);
        }
        let Ok(o) = cmd.arg(&f).output() else { continue };
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            if let Some((lib, rest)) = line.trim().split_once("=>") {
                // Sibling modules (ntdll.so, win32u.so) are loaded by Wine itself, not by ld.so.
                let sibling = f.parent().is_some_and(|d| d.join(lib.trim()).exists());
                if rest.trim() == "not found" && !sibling {
                    let module = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    out.push((module, lib.trim().to_string()));
                }
            }
        }
    }
    out
}

/// Runtime IDs something depends on: app settings, the global default, live runs.
pub fn referenced(paths: &Paths, cfg: &Config) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut m: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    if let Some(d) = &cfg.default_runtime {
        m.entry(d.clone()).or_default().push("global default".into());
    }
    if let Ok(db) = crate::config::AppDb::load(paths) {
        for a in &db.apps {
            if let Some(r) = &a.settings.runtime {
                m.entry(r.clone()).or_default().push(a.id.clone());
            }
            if let Some(run) = crate::launch::running(paths, &a.id) {
                m.entry(run.runtime).or_default().push(format!("{} (running)", a.id));
            }
        }
    }
    m
}

/// Delete a runtime WinBridge downloaded. Never touches system or Steam runtimes.
pub fn remove(paths: &Paths, cfg: &Config, rt: &Runtime) -> Result<()> {
    let base = paths.runtimes().canonicalize().map_err(|e| format!("{}: {e}", paths.runtimes().display()))?;
    let root = rt.root.canonicalize().map_err(|e| format!("{}: {e}", rt.root.display()))?;
    if rt.source != "winbridge" || !root.starts_with(&base) || root == base {
        return bail(format!("{} was not installed by WinBridge ({}); remove it with its own tool", rt.id, rt.root.display()));
    }
    if let Some(users) = referenced(paths, cfg).get(&rt.id) {
        return bail(format!("{} is in use by: {}", rt.id, users.join(", ")));
    }
    std::fs::remove_dir_all(&root).map_err(|e| format!("deleting {}: {e}", root.display()))?;
    let template = paths.data.join("templates").join(&rt.id);
    if template.is_dir() {
        std::fs::remove_dir_all(&template).map_err(|e| format!("deleting {}: {e}", template.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt(id: &str, kind: Kind, ver: &str, arches: &[&str]) -> Runtime {
        Runtime {
            id: id.into(),
            kind,
            version: ver.into(),
            source: "test".into(),
            root: "/x".into(),
            wine: "/x/wine".into(),
            wineserver: "/x/wineserver".into(),
            proton: None,
            builtin_dirs: vec![],
            arches: arches.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn pe(arch: Arch, imports: &[&str]) -> PeInfo {
        // Parse a real minimal image instead of hand-filling every field.
        let mut info = winbridge_pe::parse(&minimal_pe()[..]).unwrap();
        info.arch = arch;
        info.imports = imports.iter().map(|s| s.to_string()).collect();
        info
    }

    pub(crate) fn minimal_pe() -> Vec<u8> {
        let mut f = vec![0u8; 0x400];
        f[0..2].copy_from_slice(b"MZ");
        f[0x3c] = 0x80;
        f[0x80..0x84].copy_from_slice(b"PE\0\0");
        f[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        f[0x94..0x96].copy_from_slice(&240u16.to_le_bytes());
        f[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
        f[0x98 + 60..0x98 + 64].copy_from_slice(&0x200u32.to_le_bytes());
        f[0x98 + 68] = 2;
        f
    }

    #[test]
    fn selection_rules() {
        let rts = vec![
            rt("wine-system", Kind::Wine, "11.23", &["x86-64", "x86"]),
            rt("proton-9", Kind::Proton, "proton-9.0-3", &["x86-64", "x86"]),
            rt("proton-10", Kind::Proton, "proton-10.0-1", &["x86-64", "x86"]),
        ];
        let cfg = Config::default();
        let s = select(&rts, None, &cfg, &pe(Arch::X86, &["user32.dll"]), false).unwrap();
        assert_eq!(s.runtime.id, "wine-system");
        let s = select(&rts, None, &cfg, &pe(Arch::X86_64, &["D3D11.dll"]), false).unwrap();
        assert_eq!(s.runtime.id, "proton-10");
        let s = select(&rts, None, &cfg, &pe(Arch::X86_64, &["d3d11.dll"]), true).unwrap();
        assert_eq!(s.runtime.id, "wine-system", "installers use Wine");
        let s = select(&rts, Some("proton-9"), &cfg, &pe(Arch::X86, &[]), false).unwrap();
        assert_eq!(s.runtime.id, "proton-9");
        assert!(select(&rts, Some("nope"), &cfg, &pe(Arch::X86, &[]), false).is_err());
        assert!(select(&rts, None, &cfg, &pe(Arch::Arm64, &[]), false).is_err());
        assert!(select(&[], None, &cfg, &pe(Arch::X86, &[]), false).is_err());
    }

    #[test]
    fn natural_versions() {
        assert_eq!(version_cmp("proton-10.0", "proton-9.0"), Ordering::Greater);
        assert_eq!(version_cmp("GE-Proton11-14", "GE-Proton11-9"), Ordering::Greater);
        assert_eq!(version_cmp("11.23", "11.23"), Ordering::Equal);
    }

    #[test]
    fn system_wine_has_no_missing_libraries() {
        let Some(rt) = discover(&Paths::detect()).into_iter().find(|r| r.id == "wine-system") else { return };
        let missing = missing_libraries(&rt);
        // ntdll.so and the wine loader must resolve on the system they were built for.
        assert!(!missing.iter().any(|(m, _)| m == "ntdll.so" || m == "wine"), "{missing:?}");
    }

    #[test]
    fn system_wine_if_installed() {
        let Some(w) = which("wine") else { return };
        let rt = wine_from_bin(w, "system").expect("system wine detected");
        assert_eq!(rt.id, "wine-system");
        assert!(rt.supports(Arch::X86_64) || rt.supports(Arch::X86));
        assert_ne!(rt.version, "unknown");
    }
}
