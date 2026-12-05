//! Runtime updates: report pending system package updates, and download
//! GE-Proton releases with checksum verification.
//!
//! Downloads use the system `curl` (HTTPS only, TLS verified by curl's
//! defaults). GE-Proton publishes a `.sha512sum` file next to each tarball;
//! WinBridge refuses to unpack anything whose SHA-512 does not match it.
//! Limitation: the checksum comes from the same GitHub release, so it proves
//! integrity of the download, not authenticity of the publisher.

use crate::paths::Paths;
use crate::util::{bail, hex, Ctx, Result};
use serde::Deserialize;
use sha2::{Digest, Sha512};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const GE_API: &str = "https://api.github.com/repos/GloriousEggroll/proton-ge-custom/releases";

#[derive(Debug, Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

pub(crate) fn curl(url: &str, out: Option<&Path>) -> Result<Vec<u8>> {
    if !url.starts_with("https://") {
        return bail(format!("refusing non-HTTPS URL {url}"));
    }
    let mut c = Command::new("curl");
    c.args(["--fail", "--location", "--proto", "=https", "--proto-redir", "=https", "--silent", "--show-error"]);
    c.args(["--user-agent", "winbridge", "--max-time", "3600"]);
    if let Some(o) = out {
        c.arg("--output").arg(o).arg("--progress-bar");
        c.stderr(std::process::Stdio::inherit());
    }
    c.arg("--").arg(url);
    let o = c.output().ctx(|| "running curl")?;
    if !o.status.success() {
        return bail(format!("download failed: {url}: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(o.stdout)
}

/// Download `url` to `out` (HTTPS only, redirects too) and return the final URL after redirects.
pub(crate) fn download(url: &str, out: &Path) -> Result<String> {
    if !url.starts_with("https://") {
        return bail(format!("refusing non-HTTPS URL {url}"));
    }
    let o = Command::new("curl")
        .args(["--fail", "--location", "--proto", "=https", "--proto-redir", "=https", "--silent", "--show-error"])
        .args(["--user-agent", "winbridge", "--max-time", "3600", "--write-out", "%{url_effective}", "--output"])
        .arg(out)
        .arg("--")
        .arg(url)
        .output()
        .ctx(|| "running curl")?;
    if !o.status.success() {
        return bail(format!("download failed: {url}: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Release tags name a URL path segment, the runtime directory and the cached tarball.
fn valid_tag(t: &str) -> bool {
    !t.is_empty() && !t.starts_with('.') && t.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
}

pub fn ge_release(tag: Option<&str>) -> Result<Release> {
    let url = match tag {
        Some(t) if valid_tag(t) => format!("{GE_API}/tags/{t}"),
        Some(t) => return bail(format!("invalid release tag '{t}'")),
        None => format!("{GE_API}/latest"),
    };
    Ok(serde_json::from_slice(&curl(&url, None)?)?)
}

/// Pick the x86-64 tarball and its checksum file from a release.
pub fn ge_assets(r: &Release) -> Result<(&Asset, &Asset)> {
    // The tag comes from the network and names the runtime directory and the cached tarball.
    if !valid_tag(&r.tag_name) {
        return bail(format!("refusing release with unexpected tag name '{}'", r.tag_name));
    }
    let arch = std::env::consts::ARCH;
    let tar = r
        .assets
        .iter()
        .find(|a| a.name == format!("{}-{arch}.tar.gz", r.tag_name))
        .or_else(|| r.assets.iter().find(|a| a.name == format!("{}.tar.gz", r.tag_name)))
        .ok_or_else(|| format!("release {} has no {arch} tarball", r.tag_name))?;
    let sum_name = tar.name.trim_end_matches(".tar.gz").to_string() + ".sha512sum";
    let sum = r.assets.iter().find(|a| a.name == sum_name).ok_or_else(|| format!("release {} has no {sum_name}", r.tag_name))?;
    Ok((tar, sum))
}

fn sha512_file(p: &Path) -> Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha512::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

/// Parse a `sha512sum`-format line for `file`.
pub fn expected_hash(sumfile: &str, file: &str) -> Option<String> {
    sumfile.lines().find_map(|l| {
        let (h, name) = l.split_once(char::is_whitespace)?;
        let name = name.trim().trim_start_matches('*');
        (Path::new(name).file_name()?.to_str()? == file && h.len() == 128 && h.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| h.to_ascii_lowercase())
    })
}

pub fn install_ge(paths: &Paths, tag: Option<&str>) -> Result<PathBuf> {
    crate::launch::refuse_root()?;
    let rel = ge_release(tag)?;
    let (tar, sum) = ge_assets(&rel)?;
    let dest = paths.runtimes().join(&rel.tag_name);
    if dest.exists() {
        return bail(format!("{} is already installed at {}", rel.tag_name, dest.display()));
    }
    std::fs::create_dir_all(&paths.cache)?;
    let tarball = paths.cache.join(&tar.name);
    eprintln!("downloading {} ({})", tar.name, crate::util::human_size(tar.size));
    let sums = String::from_utf8_lossy(&curl(&sum.browser_download_url, None)?).into_owned();
    let want = expected_hash(&sums, &tar.name).ok_or_else(|| format!("{} does not list {}", sum.name, tar.name))?;
    // A complete earlier download is reused only if it still matches the published checksum.
    let cached = tarball.exists() && sha512_file(&tarball).is_ok_and(|h| h == want);
    if cached {
        eprintln!("using verified cached download {}", tarball.display());
    } else {
        curl(&tar.browser_download_url, Some(&tarball))?;
    }
    let got = sha512_file(&tarball)?;
    if got != want {
        let _ = std::fs::remove_file(&tarball);
        return bail(format!("SHA-512 mismatch for {}: expected {want}, got {got}. Download deleted", tar.name));
    }
    eprintln!("SHA-512 verified");
    // Unpack into a staging dir on the same filesystem, then rename into place.
    let staging = paths.runtimes().join(format!(".staging-{}", std::process::id()));
    std::fs::create_dir_all(&staging)?;
    // GNU tar: strips leading '/', refuses '..' members; never restore owners.
    let st = Command::new("tar")
        .args(["-xzf"])
        .arg(&tarball)
        .arg("-C")
        .arg(&staging)
        .args(["--no-same-owner", "--no-overwrite-dir"])
        .status()?;
    if !st.success() {
        let _ = std::fs::remove_dir_all(&staging);
        return bail("unpacking failed");
    }
    // The top folder is the tag, or tag-arch in newer releases: accept exactly one folder holding `proton`.
    let tops: Vec<PathBuf> = std::fs::read_dir(&staging)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("proton").is_file())
        .collect();
    let [top] = tops.as_slice() else {
        let _ = std::fs::remove_dir_all(&staging);
        return bail(format!("archive does not contain exactly one Proton folder (found {})", tops.len()));
    };
    let top = top.clone();
    std::fs::rename(&top, &dest)?;
    std::fs::remove_dir_all(&staging)?;
    std::fs::remove_file(&tarball)?;
    Ok(dest)
}

const ARCH_ARCHIVE: &str = "https://archive.archlinux.org/packages/w/wine/";
const PACMAN_KEYRING: &str = "/etc/pacman.d/gnupg/pubring.gpg";
const REVOKED_KEYS: &str = "/usr/share/pacman/keyrings/archlinux-revoked";

/// Wine package versions (`11.22-1`) in the Arch Linux Archive, oldest first.
pub fn wine_archive_versions() -> Result<Vec<String>> {
    let html = String::from_utf8_lossy(&curl(ARCH_ARCHIVE, None)?).into_owned();
    Ok(parse_archive_index(&html))
}

pub fn parse_archive_index(html: &str) -> Vec<String> {
    let mut v: Vec<String> = html
        .split('"')
        .filter_map(|t| t.strip_prefix("wine-")?.strip_suffix("-x86_64.pkg.tar.zst").map(str::to_string))
        .filter(|v| v.chars().all(|c| c.is_ascii_alphanumeric() || ".-_+~".contains(c)) && v.contains('-'))
        .collect();
    v.sort_by(|a, b| crate::runtime::version_cmp(a, b));
    v.dedup();
    v
}

/// Verify a detached package signature against pacman's keyring with `gpgv`
/// (no root, no trust database), then reject keys Arch has revoked.
/// Returns the signing key's primary fingerprint.
pub fn verify_arch_signature(pkg: &Path, sig: &Path) -> Result<String> {
    let o = Command::new("gpgv")
        .args(["--status-fd", "1", "--keyring", PACMAN_KEYRING])
        .arg(sig)
        .arg(pkg)
        .output()
        .ctx(|| "running gpgv")?;
    let status = String::from_utf8_lossy(&o.stdout);
    // [GNUPG:] VALIDSIG <sig-key-fpr> <date> <ts> <expire> <ver> <rsvd> <pk-algo> <hash-algo> <class> <primary-fpr>
    let fields: Vec<&str> = status
        .lines()
        .find_map(|l| l.strip_prefix("[GNUPG:] VALIDSIG "))
        .map(|l| l.split_whitespace().collect())
        .unwrap_or_default();
    if !o.status.success() || fields.is_empty() {
        return bail(format!("signature check FAILED for {}: {}", pkg.display(), String::from_utf8_lossy(&o.stderr).trim()));
    }
    let primary = fields.last().copied().unwrap_or_default().to_ascii_uppercase();
    let subkey = fields[0].to_ascii_uppercase();
    let revoked = std::fs::read_to_string(REVOKED_KEYS).unwrap_or_default();
    if revoked.lines().any(|r| {
        let r = r.trim().to_ascii_uppercase();
        !r.is_empty() && (r == primary || r == subkey)
    }) {
        return bail(format!("{} is signed by a revoked Arch key ({primary})", pkg.display()));
    }
    Ok(primary)
}

/// Install a Wine version from the Arch Linux Archive into `<data>/runtimes/wine-<version>`.
/// `version` is `11.22` (newest package release) or `11.22-1`.
pub fn install_wine(paths: &Paths, version: &str) -> Result<PathBuf> {
    crate::launch::refuse_root()?;
    let all = wine_archive_versions()?;
    let pick = all
        .iter()
        .rev()
        .find(|v| v.as_str() == version || v.rsplit_once('-').is_some_and(|(pv, _)| pv == version))
        .ok_or_else(|| format!("wine {version} is not in the Arch Linux Archive (see `winbridge update --list-wine`)"))?
        .clone();
    let dest = paths.runtimes().join(format!("wine-{pick}"));
    if dest.exists() {
        return bail(format!("wine {pick} is already installed at {}", dest.display()));
    }
    std::fs::create_dir_all(&paths.cache)?;
    let file = format!("wine-{pick}-x86_64.pkg.tar.zst");
    let pkg = paths.cache.join(&file);
    let sig = paths.cache.join(format!("{file}.sig"));
    eprintln!("downloading {file}");
    curl(&format!("{ARCH_ARCHIVE}{file}.sig"), Some(&sig))?;
    curl(&format!("{ARCH_ARCHIVE}{file}"), Some(&pkg))?;
    let cleanup = || {
        let _ = std::fs::remove_file(&pkg);
        let _ = std::fs::remove_file(&sig);
    };
    let key = match verify_arch_signature(&pkg, &sig) {
        Ok(k) => k,
        Err(e) => {
            cleanup();
            return Err(e);
        }
    };
    eprintln!("signature OK (Arch packager key {key})");
    let staging = paths.runtimes().join(format!(".staging-{}", std::process::id()));
    std::fs::create_dir_all(&staging)?;
    let st = Command::new("tar")
        .arg("--zstd")
        .arg("-xf")
        .arg(&pkg)
        .arg("-C")
        .arg(&staging)
        .args(["--no-same-owner", "usr"])
        .status()?;
    cleanup();
    if !st.success() || !staging.join("usr/bin/wine").is_file() {
        let _ = std::fs::remove_dir_all(&staging);
        return bail("unpacking the package failed (no usr/bin/wine)");
    }
    std::fs::rename(staging.join("usr"), &dest)?;
    std::fs::remove_dir_all(&staging)?;
    std::fs::write(dest.join(".winbridge-source"), format!("{ARCH_ARCHIVE}{file}\nsigned-by {key}\n"))?;
    if let Some(rt) = crate::runtime::discover(paths).into_iter().find(|r| r.root == dest) {
        for (module, lib) in crate::runtime::missing_libraries(&rt) {
            eprintln!("warning: {module} needs {lib}, which this system does not have");
        }
    }
    Ok(dest)
}

/// Pending updates for runtime and kernel packages, from `checkupdates` (pacman-contrib),
/// which syncs a private copy of the package database and never touches the system one.
pub fn pending_system_updates() -> Result<Vec<String>> {
    if crate::util::which("checkupdates").is_none() {
        return bail("checkupdates not found (install pacman-contrib)");
    }
    let o = Command::new("checkupdates").output()?;
    // Exit 2 means "no updates".
    if !o.status.success() && o.status.code() != Some(2) {
        return bail(format!("checkupdates failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    let watch = ["wine", "wine-mono", "wine-gecko", "linux", "linux-lts", "vulkan-radeon", "vulkan-intel", "nvidia-utils", "mesa", "lib32-mesa", "steam"];
    Ok(String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter(|l| l.split_whitespace().next().is_some_and(|p| watch.contains(&p)))
        .map(str::to_string)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_lines() {
        let h = "a".repeat(128);
        assert_eq!(expected_hash(&format!("{h}  GE-Proton11-14-x86_64.tar.gz\n"), "GE-Proton11-14-x86_64.tar.gz"), Some(h.clone()));
        assert_eq!(expected_hash(&format!("{h} *./dir/x.tar.gz"), "x.tar.gz"), Some(h.clone()));
        assert_eq!(expected_hash(&format!("{h}  other.tar.gz"), "x.tar.gz"), None);
        assert_eq!(expected_hash("abc  x.tar.gz", "x.tar.gz"), None);
    }

    #[test]
    fn archive_index_parsing() {
        let html = r#"<a href="wine-9.9-1-x86_64.pkg.tar.zst">x</a> <a href="wine-9.9-1-x86_64.pkg.tar.zst.sig">s</a>
<a href="wine-11.22-1-x86_64.pkg.tar.zst">x</a><a href="wine-10.0-2-x86_64.pkg.tar.zst">x</a><a href="wine-x;rm-x86_64.pkg.tar.zst">bad</a>"#;
        assert_eq!(parse_archive_index(html), vec!["9.9-1", "10.0-2", "11.22-1"]);
    }

    #[test]
    fn rejects_bad_signature() {
        if crate::util::which("gpgv").is_none() || !Path::new(PACMAN_KEYRING).exists() {
            return;
        }
        let d = std::env::temp_dir().join(format!("wb-sig-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("p"), b"payload").unwrap();
        std::fs::write(d.join("p.sig"), b"not a signature").unwrap();
        assert!(verify_arch_signature(&d.join("p"), &d.join("p.sig")).is_err());
        // A real signed package from the pacman cache verifies, and tampering breaks it.
        let cache = std::fs::read_dir("/var/cache/pacman/pkg").ok().and_then(|rd| {
            rd.flatten().map(|e| e.path()).find(|p| {
                p.to_string_lossy().ends_with(".pkg.tar.zst") && p.with_extension("zst.sig").exists() && std::fs::metadata(p).is_ok_and(|m| m.len() < 2_000_000)
            })
        });
        if let Some(pkg) = cache {
            assert!(verify_arch_signature(&pkg, &pkg.with_extension("zst.sig")).is_ok(), "{}", pkg.display());
            let mut bytes = std::fs::read(&pkg).unwrap();
            let n = bytes.len() / 2;
            bytes[n] ^= 0xff;
            std::fs::write(d.join("t"), bytes).unwrap();
            assert!(verify_arch_signature(&d.join("t"), &pkg.with_extension("zst.sig")).is_err());
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn asset_choice() {
        let a = |n: &str| Asset { name: n.into(), browser_download_url: format!("https://x/{n}"), size: 1 };
        let r = Release {
            tag_name: "GE-Proton11-14".into(),
            assets: vec![
                a("GE-Proton11-14-aarch64.tar.gz"),
                a("GE-Proton11-14-aarch64.sha512sum"),
                a("GE-Proton11-14-x86_64.tar.gz"),
                a("GE-Proton11-14-x86_64.sha512sum"),
            ],
        };
        let (t, s) = ge_assets(&r).unwrap();
        assert_eq!(t.name, format!("GE-Proton11-14-{}.tar.gz", std::env::consts::ARCH));
        assert!(s.name.ends_with(".sha512sum"));
        assert!(curl("http://insecure", None).is_err());
    }

    /// `tag_name` comes from the network and becomes a path under runtimes/ and cache/.
    #[test]
    fn hostile_release_tag_is_refused() {
        for tag in ["../../../.config/autostart/x", "/tmp/x", "a/b", ".."] {
            let arch = std::env::consts::ARCH;
            let a = |n: String| Asset { browser_download_url: format!("https://x/{n}"), name: n, size: 1 };
            let r = Release { tag_name: tag.into(), assets: vec![a(format!("{tag}-{arch}.tar.gz")), a(format!("{tag}-{arch}.sha512sum"))] };
            assert!(ge_assets(&r).is_err(), "{tag}");
        }
        // User-given tags are checked the same way, before any request (`/tags/..` would reach `/releases`).
        for tag in ["..", ".", "", "a/b"] {
            assert!(ge_release(Some(tag)).unwrap_err().to_string().contains("invalid release tag"), "{tag}");
        }
    }
}
