//! Compatibility profile management: add, remove, list, match, and import
//! from a URL with mandatory verification (a pinned SHA-256, or an OpenPGP
//! signature checked with `gpgv` against a keyring the user chose).
//!
//! WinBridge ships no profile database of its own: there is no verified
//! compatibility data to ship yet. Importing is the opt-in path for
//! collections someone curates and signs.

use crate::config::{load_profiles, validate_settings, Profile};
use crate::paths::Paths;
use crate::util::{bail, sha256_bytes, slug, write_json, Ctx, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A profile file holds one profile or a list (a bundle).
#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    Many(Vec<Profile>),
    One(Box<Profile>),
}

fn parse(bytes: &[u8]) -> Result<Vec<Profile>> {
    let profiles = match serde_json::from_slice::<OneOrMany>(bytes).ctx(|| "not a profile or a list of profiles")? {
        OneOrMany::Many(v) => v,
        OneOrMany::One(p) => vec![*p],
    };
    for p in &profiles {
        if p.name.trim().is_empty() {
            return bail("every profile needs a non-empty \"name\"");
        }
        if p.exe_name.is_none() && p.sha256.is_none() {
            return bail(format!("profile '{}' matches nothing (set exe_name or sha256)", p.name));
        }
        if let Some(h) = &p.sha256 {
            if h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                return bail(format!("profile '{}': sha256 must be 64 hex characters", p.name));
            }
        }
        validate_settings(&p.settings).ctx(|| format!("profile '{}'", p.name))?;
    }
    Ok(profiles)
}

fn store(paths: &Paths, profiles: &[Profile], force: bool) -> Result<Vec<PathBuf>> {
    let dir = paths.profiles_dir();
    let targets: Vec<PathBuf> = profiles.iter().map(|p| dir.join(format!("{}.json", slug(&p.name)))).collect();
    let mut seen = std::collections::HashSet::new();
    if let Some(t) = targets.iter().find(|t| !seen.insert(*t)) {
        return bail(format!("two profiles would both be stored as {}; give them distinct names", t.display()));
    }
    if !force {
        if let Some(t) = targets.iter().find(|t| t.exists()) {
            return bail(format!("{} already exists (use --force to replace)", t.display()));
        }
    }
    for (p, t) in profiles.iter().zip(&targets) {
        write_json(t, p)?;
    }
    Ok(targets)
}

pub fn add(paths: &Paths, file: &Path, force: bool) -> Result<Vec<PathBuf>> {
    let bytes = std::fs::read(file).ctx(|| format!("reading {}", file.display()))?;
    store(paths, &parse(&bytes)?, force)
}

/// Validate profile files and merge them into one bundle (a JSON list) for publishing.
pub fn bundle(files: &[PathBuf], out: &Path) -> Result<usize> {
    let mut all: Vec<Profile> = Vec::new();
    for f in files {
        let bytes = std::fs::read(f).ctx(|| format!("reading {}", f.display()))?;
        all.extend(parse(&bytes).ctx(|| f.display().to_string())?);
    }
    let mut names = std::collections::HashSet::new();
    if let Some(dup) = all.iter().find(|p| !names.insert(slug(&p.name))) {
        return bail(format!("duplicate profile name '{}'", dup.name));
    }
    write_json(out, &all)?;
    Ok(all.len())
}

pub fn remove(paths: &Paths, name: &str) -> Result<PathBuf> {
    let hit = load_profiles(paths)?
        .into_iter()
        .find(|(f, p)| p.name.eq_ignore_ascii_case(name) || f.file_stem().is_some_and(|s| s == name))
        .ok_or_else(|| format!("no profile named '{name}' (see `winbridge profiles list`)"))?;
    std::fs::remove_file(&hit.0)?;
    Ok(hit.0)
}

pub fn matching(paths: &Paths, exe: &Path) -> Result<Vec<(PathBuf, Profile)>> {
    let sha = crate::util::sha256_file(exe)?;
    Ok(load_profiles(paths)?.into_iter().filter(|(_, p)| p.matches(exe, &sha)).collect())
}

pub enum Trust<'a> {
    /// The expected SHA-256 of the downloaded file, obtained out of band.
    Sha256(&'a str),
    /// Detached signature URL and the keyring (binary OpenPGP keyring file) to check it with.
    Signature { sig_url: &'a str, keyring: &'a Path },
}

/// An HTTPS URL or a local file.
fn fetch(src: &str) -> Result<Vec<u8>> {
    if src.contains("://") {
        crate::update::curl(src, None)
    } else {
        std::fs::read(src).ctx(|| format!("reading {src}"))
    }
}

pub fn import(paths: &Paths, url: &str, trust: Trust, force: bool) -> Result<Vec<PathBuf>> {
    let data = fetch(url)?;
    match trust {
        Trust::Sha256(want) => {
            let got = sha256_bytes(&data);
            if !got.eq_ignore_ascii_case(want.trim()) {
                return bail(format!("SHA-256 mismatch: expected {want}, got {got}; nothing imported"));
            }
        }
        Trust::Signature { sig_url, keyring } => {
            if !keyring.is_file() {
                return bail(format!("keyring {} not found", keyring.display()));
            }
            let sig = fetch(sig_url)?;
            // Not a predictable name in shared /tmp: another user could plant links there.
            let tmp = paths.cache.join(format!("profile-import-{}", std::process::id()));
            std::fs::create_dir_all(&tmp)?;
            std::fs::write(tmp.join("data"), &data)?;
            std::fs::write(tmp.join("data.sig"), &sig)?;
            let o = Command::new("gpgv")
                .arg("--keyring")
                .arg(keyring.canonicalize()?)
                .arg(tmp.join("data.sig"))
                .arg(tmp.join("data"))
                .output()
                .ctx(|| "running gpgv");
            let _ = std::fs::remove_dir_all(&tmp);
            let o = o?;
            if !o.status.success() {
                return bail(format!("signature check FAILED; nothing imported: {}", String::from_utf8_lossy(&o.stderr).trim()));
            }
        }
    }
    store(paths, &parse(&data)?, force)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_paths() -> Paths {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let r = std::env::temp_dir().join(format!("wb-prof-{}-{n}", std::process::id()));
        Paths { config: r.join("c"), data: r.join("d"), state: r.join("s"), cache: r.join("k") }
    }

    #[test]
    fn parse_validates() {
        assert_eq!(parse(br#"{"name":"A","exe_name":"a.exe"}"#).unwrap().len(), 1);
        assert_eq!(parse(r#"[{"name":"A","exe_name":"a.exe"},{"name":"B","sha256":"%"}]"#.replace("%", &"a".repeat(64)).as_bytes()).unwrap().len(), 2);
        assert!(parse(br#"{"name":"","exe_name":"a.exe"}"#).is_err());
        assert!(parse(br#"{"name":"A"}"#).is_err(), "matches nothing");
        assert!(parse(br#"{"name":"A","sha256":"zz"}"#).is_err());
        assert!(parse(br#"{"name":"A","exe_name":"a","settings":{"dll_overrides":{"x;y":"n"}}}"#).is_err());
        assert!(parse(b"not json").is_err());
    }

    /// Full signed-import flow with a throwaway OpenPGP key.
    #[test]
    fn signed_import_accepts_good_and_rejects_tampered() {
        if crate::util::which("gpg").is_none() || crate::util::which("gpgv").is_none() {
            return;
        }
        let p = tmp_paths();
        // Short path: gpg-agent's socket must fit the 108-byte sun_path limit.
        let g = PathBuf::from(format!("/tmp/wbg-{}", std::process::id()));
        std::fs::create_dir_all(&g).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&g, std::fs::Permissions::from_mode(0o700)).unwrap();
        let gpg = |args: &[&str]| {
            Command::new("gpg").arg("--homedir").arg(&g).args(["--batch", "--quiet", "--pinentry-mode", "loopback", "--passphrase", ""]).args(args).output().unwrap()
        };
        assert!(gpg(&["--quick-gen-key", "WinBridge Test <test@invalid>", "ed25519", "sign", "1d"]).status.success());
        std::fs::create_dir_all(&p.cache).unwrap();
        let bundle = p.cache.join("bundle.json");
        std::fs::write(&bundle, br#"[{"name":"Signed One","exe_name":"one.exe"}]"#).unwrap();
        assert!(gpg(&["--detach-sign", "-o", p.cache.join("bundle.json.sig").to_str().unwrap(), bundle.to_str().unwrap()]).status.success());
        let ring = p.cache.join("ring.gpg");
        std::fs::write(&ring, gpg(&["--export"]).stdout).unwrap();
        let sig = p.cache.join("bundle.json.sig");
        let t = || Trust::Signature { sig_url: sig.to_str().unwrap(), keyring: &ring };
        assert_eq!(import(&p, bundle.to_str().unwrap(), t(), false).unwrap().len(), 1);
        std::fs::write(&bundle, br#"[{"name":"Signed One","exe_name":"evil.exe"}]"#).unwrap();
        assert!(import(&p, bundle.to_str().unwrap(), t(), true).is_err(), "tampered bundle must be refused");
        let h = sha256_bytes(&std::fs::read(&bundle).unwrap());
        assert!(import(&p, bundle.to_str().unwrap(), Trust::Sha256(&"0".repeat(64)), true).is_err());
        assert!(import(&p, bundle.to_str().unwrap(), Trust::Sha256(&h), true).is_ok());
        let _ = Command::new("gpgconf").arg("--homedir").arg(&g).args(["--kill", "all"]).status();
        let _ = std::fs::remove_dir_all(&g);
        std::fs::remove_dir_all(p.config.parent().unwrap()).unwrap();
    }

    /// Another local user can pre-create a predictable directory in /tmp; the
    /// downloaded data must never be written through links planted there.
    #[test]
    fn signed_import_does_not_write_through_planted_tmp_links() {
        if crate::util::which("gpgv").is_none() {
            return;
        }
        let p = tmp_paths();
        std::fs::create_dir_all(&p.cache).unwrap();
        let victim = p.cache.join("victim");
        std::fs::write(&victim, b"precious").unwrap();
        let planted = std::env::temp_dir().join(format!("wb-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&planted);
        std::fs::create_dir_all(&planted).unwrap();
        std::os::unix::fs::symlink(&victim, planted.join("data")).unwrap();
        let bundle = p.cache.join("bundle.json");
        std::fs::write(&bundle, br#"{"name":"X","exe_name":"x.exe"}"#).unwrap();
        let ring = p.cache.join("ring.gpg");
        std::fs::write(&ring, b"").unwrap();
        let sig = p.cache.join("bundle.json.sig");
        std::fs::write(&sig, b"x").unwrap();
        let r = import(&p, bundle.to_str().unwrap(), Trust::Signature { sig_url: sig.to_str().unwrap(), keyring: &ring }, false);
        let after = std::fs::read(&victim).unwrap();
        let _ = std::fs::remove_dir_all(&planted);
        std::fs::remove_dir_all(p.config.parent().unwrap()).unwrap();
        assert!(r.is_err(), "bad signature must be refused");
        assert_eq!(after, b"precious", "import wrote through a link planted in /tmp");
    }

    #[test]
    fn profiles_with_the_same_file_name_are_not_silently_dropped() {
        let p = tmp_paths();
        std::fs::create_dir_all(&p.cache).unwrap();
        let f = p.cache.join("two.json");
        // Both names map to my-game.json.
        std::fs::write(&f, br#"[{"name":"My Game","exe_name":"a.exe"},{"name":"my game!","exe_name":"b.exe"}]"#).unwrap();
        let r = add(&p, &f, false);
        let stored = load_profiles(&p).map(|v| v.len()).unwrap_or(0);
        std::fs::remove_dir_all(p.config.parent().unwrap()).unwrap();
        assert!(r.is_err(), "reported {r:?} but only {stored} profile file was written");
    }

    #[test]
    fn bundle_validates_and_rejects_duplicates() {
        let p = tmp_paths();
        std::fs::create_dir_all(&p.cache).unwrap();
        let a = p.cache.join("a.json");
        let b = p.cache.join("b.json");
        std::fs::write(&a, br#"{"name":"One","exe_name":"one.exe"}"#).unwrap();
        std::fs::write(&b, br#"[{"name":"Two","exe_name":"two.exe"}]"#).unwrap();
        let out = p.cache.join("bundle.json");
        assert_eq!(bundle(&[a.clone(), b.clone()], &out).unwrap(), 2);
        assert_eq!(parse(&std::fs::read(&out).unwrap()).unwrap().len(), 2);
        assert!(bundle(&[a.clone(), a.clone()], &out).is_err(), "duplicate names");
        std::fs::write(&b, br#"{"name":"Bad","exe_name":"x","settings":{"env":{"A=B":"1"}}}"#).unwrap();
        assert!(bundle(&[a, b], &out).is_err(), "invalid profile");
        std::fs::remove_dir_all(p.config.parent().unwrap()).unwrap();
    }

    #[test]
    fn add_list_match_remove() {
        let p = tmp_paths();
        let f = p.cache.join("prof.json");
        std::fs::create_dir_all(&p.cache).unwrap();
        std::fs::write(&f, br#"{"name":"My Game Fix","exe_name":"game.exe","settings":{"env":{"A":"1"}}}"#).unwrap();
        let out = add(&p, &f, false).unwrap();
        assert!(out[0].ends_with("my-game-fix.json"));
        assert!(add(&p, &f, false).is_err(), "no silent overwrite");
        assert!(add(&p, &f, true).is_ok());
        let exe = p.cache.join("Game.EXE");
        std::fs::write(&exe, b"x").unwrap();
        assert_eq!(matching(&p, &exe).unwrap().len(), 1);
        remove(&p, "my game fix").unwrap();
        assert!(load_profiles(&p).unwrap().is_empty());
        std::fs::remove_dir_all(p.config.parent().unwrap()).unwrap();
    }
}
