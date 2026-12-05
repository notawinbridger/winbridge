//! Microsoft redistributable installers (Visual C++ runtime) for an app's
//! prefix, with Authenticode verification before anything runs.
//!
//! Trust chain:
//! 1. Downloads go over HTTPS only and must end on a `*.microsoft.com` host.
//! 2. `osslsigncode verify` checks the file's Authenticode signature, its
//!    timestamp and the certificate revocation lists against the pinned
//!    Microsoft roots in `data/certs/microsoft-roots.pem`: Root CA 2010
//!    (timestamps), Root CA 2011 (code signing) and Time Stamp Root 2014.
//!    "Microsoft Identity Verification Root 2020" is deliberately excluded,
//!    because it issues certificates to third parties.
//! 3. The signer must be `CN=Microsoft Corporation,O=Microsoft Corporation`.
//!
//! Sources: learn.microsoft.com/cpp/windows/latest-supported-vc-redist (URLs),
//! learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files (switches),
//! microsoft.com/pkiops/docs/repository.htm (root thumbprints, verified 2026-11-28).
//!
//! `mono` (Wine Mono, Wine's .NET Framework replacement) is not from Microsoft and has its own
//! trust chain: the version and SHA-256 come from the app's Wine runtime (`appwiz.cpl`, the file
//! Wine itself checks downloads with), whose package the distribution signed.

use crate::config::{App, Config};
use crate::launch::{launch, Options};
use crate::paths::Paths;
use crate::util::{bail, Ctx, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MS_ROOTS_PEM: &str = include_str!("../../../data/certs/microsoft-roots.pem");

/// SHA-256 fingerprints of the pinned roots (2010, 2011, Time Stamp 2014).
pub const MS_ROOT_SHA256: [&str; 3] = [
    "DF545BF919A2439C36983B54CDFC903DFA4F37D3996D8D84B4C31EEC6F3C163E",
    "847DF6A78497943F27FC72EB93F9A637320A02B561D0A91B09E87A7807ED7C61",
    "65AF95F4BE86847344634282F941B2E605063EF0C8542F014CA088D182109E4F",
];

pub struct Redist {
    pub id: &'static str,
    pub description: &'static str,
    pub url: &'static str,
    pub file: &'static str,
    pub args: &'static [&'static str],
}

/// Only packages whose download link and switches Microsoft documents.
pub const CATALOG: [Redist; 2] = [
    Redist {
        id: "vcrun-x64",
        description: "Visual C++ v14 Redistributable (VS 2017-2026), x64 (also contains ARM64)",
        url: "https://aka.ms/vc14/vc_redist.x64.exe",
        file: "vc_redist.x64.exe",
        args: &["/install", "/quiet", "/norestart"],
    },
    Redist {
        id: "vcrun-x86",
        description: "Visual C++ v14 Redistributable (VS 2017-2026), x86 (needed by 32-bit programs)",
        url: "https://aka.ms/vc14/vc_redist.x86.exe",
        file: "vc_redist.x86.exe",
        args: &["/install", "/quiet", "/norestart"],
    },
];

/// `redist install <app> mono`: Wine Mono for .NET Framework programs (see the module docs).
pub const MONO_ID: &str = "mono";
pub const MONO_DESCRIPTION: &str = "Wine Mono: .NET Framework 4.x replacement for Wine (version and SHA-256 from the app's Wine)";

/// The Wine Mono version a Wine build installs and the SHA-256 values it embeds, from its
/// `appwiz.cpl`: the UTF-16 file name `wine-mono-<version>-x86.msi` and runs of 64 hex digits
/// (Wine Mono's and Wine Gecko's).
pub fn mono_expectation(appwiz: &[u8]) -> Option<(String, Vec<String>)> {
    let needle: Vec<u8> = "wine-mono-".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let start = appwiz.windows(needle.len()).position(|w| w == needle.as_slice())? + needle.len();
    let rest: String = appwiz[start..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take(40)
        .map_while(|u| char::from_u32(u as u32)).take_while(|c| *c != '\0').collect();
    let version = rest.strip_suffix("-x86.msi")?;
    if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let mut hashes = Vec::new();
    for run in appwiz.split(|b| !b.is_ascii_hexdigit()) {
        if run.len() == 64 {
            hashes.push(String::from_utf8_lossy(run).to_ascii_lowercase());
        }
    }
    (!hashes.is_empty()).then(|| (version.to_string(), hashes))
}

/// Wine's own download cache: Wine installs Wine Mono from here, without asking, when a prefix needs it.
fn wine_cache() -> PathBuf {
    match std::env::var_os("XDG_CACHE_HOME") {
        Some(d) if Path::new(&d).is_absolute() => PathBuf::from(d).join("wine"),
        _ => crate::paths::home().join(".cache/wine"),
    }
}

fn install_mono(paths: &Paths, cfg: &Config, app: &App) -> Result<i32> {
    let rt = crate::launch::runtime_for(paths, cfg, app)?;
    if rt.kind != crate::runtime::Kind::Wine {
        return bail(format!("{} is a Proton runtime: Proton brings its own Wine Mono", rt.id));
    }
    let appwiz = rt.builtin_dirs.iter().map(|(_, d)| d.join("appwiz.cpl")).find(|p| p.is_file())
        .ok_or_else(|| format!("{} has no appwiz.cpl to read the Wine Mono version from", rt.id))?;
    let (version, hashes) = mono_expectation(&std::fs::read(&appwiz)?)
        .ok_or_else(|| format!("no Wine Mono version and checksum found in {}", appwiz.display()))?;
    let name = format!("wine-mono-{version}-x86.msi");
    let dir = wine_cache();
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(&name);
    let ok = |f: &Path| crate::util::sha256_file(f).is_ok_and(|h| hashes.contains(&h.to_ascii_lowercase()));
    if !ok(&file) {
        let tmp = dir.join(format!("{name}.part"));
        let got = crate::update::download(&format!("https://dl.winehq.org/wine/wine-mono/{version}/{name}"), &tmp);
        if got.is_err() || !ok(&tmp) {
            let _ = std::fs::remove_file(&tmp);
            got?;
            return bail(format!("{name}: SHA-256 does not match the value in {}; refusing", appwiz.display()));
        }
        std::fs::rename(&tmp, &file).ctx(|| format!("saving {}", file.display()))?;
    }
    eprintln!("verified {name} against {} ({} {})", appwiz.display(), rt.id, rt.version);
    eprintln!("installing Wine Mono {version} into {}", app.wineprefix().display());
    let opts = Options { args: vec!["/qn".into()], wait_all: Some(true), ..Default::default() };
    launch(paths, cfg, app, &file, &opts)
}

/// Windows Installer exit codes (learn.microsoft.com/windows/win32/msi/error-codes).
/// Returns (success, meaning). 0, 1641 and 3010 indicate success per that page.
pub fn describe_exit(code: i32) -> (bool, &'static str) {
    match code {
        0 => (true, "installed"),
        3010 => (true, "installed; a restart is required (ERROR_SUCCESS_REBOOT_REQUIRED). In Wine, restarting the app's prefix is enough"),
        1641 => (true, "installed; the installer initiated a restart (ERROR_SUCCESS_REBOOT_INITIATED)"),
        1638 => (true, "another version is already installed (ERROR_PRODUCT_VERSION); nothing changed"),
        1602 => (false, "cancelled (ERROR_INSTALL_USEREXIT)"),
        1603 => (false, "fatal error during installation (ERROR_INSTALL_FAILURE); see the log"),
        1618 => (false, "another installation is in progress (ERROR_INSTALL_ALREADY_RUNNING)"),
        _ => (false, "unexpected exit code; see the log"),
    }
}

/// Check a package ID: a catalog entry, or `mono` (None).
pub fn find(id: &str) -> Result<Option<&'static Redist>> {
    if id == MONO_ID {
        return Ok(None);
    }
    CATALOG.iter().find(|r| r.id == id).map(Some).ok_or_else(|| {
        let ids: Vec<&str> = CATALOG.iter().map(|r| r.id).chain([MONO_ID]).collect();
        format!("unknown redistributable '{id}' (available: {})", ids.join(", ")).into()
    })
}

fn host_of(url: &str) -> Option<&str> {
    url.strip_prefix("https://")?.split(['/', '?', '#']).next()?.rsplit('@').next()?.split(':').next()
}

pub fn microsoft_host(url: &str) -> bool {
    host_of(url).is_some_and(|h| h == "microsoft.com" || h.ends_with(".microsoft.com"))
}

/// Check the Authenticode signature. Returns the signer subject on success.
pub fn verify_authenticode(file: &Path, roots: &Path) -> Result<String> {
    let o = Command::new("osslsigncode")
        .arg("verify")
        .arg("-in")
        .arg(file)
        .arg("-CAfile")
        .arg(roots)
        .arg("-TSA-CAfile")
        .arg(roots)
        .output()
        .map_err(|e| format!("osslsigncode is required for verification ({e}); see docs/security.md"))?;
    let out = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    if !o.status.success() || !out.lines().any(|l| l.trim() == "Signature verification: ok") || !out.contains("\nSucceeded") {
        let reason = out.lines().filter(|l| l.contains("rror") || l.contains("failed") || l.contains("No signature")).take(3).collect::<Vec<_>>().join("; ");
        return bail(format!("Authenticode verification FAILED for {}: {reason}", file.display()));
    }
    // The first Subject after "Signer's certificate:" is the signing certificate itself.
    let signer = out
        .split("Signer's certificate:")
        .nth(1)
        .and_then(|s| s.lines().find_map(|l| l.trim().strip_prefix("Subject: ")))
        .unwrap_or_default()
        .to_string();
    if !signer.starts_with("CN=Microsoft Corporation,O=Microsoft Corporation,") {
        return bail(format!("{} is validly signed, but not by Microsoft Corporation ({signer})", file.display()));
    }
    Ok(signer)
}

fn roots_file(paths: &Paths) -> Result<PathBuf> {
    let p = paths.cache.join("microsoft-roots.pem");
    std::fs::create_dir_all(&paths.cache)?;
    std::fs::write(&p, MS_ROOTS_PEM)?;
    Ok(p)
}

/// Download (or reuse), verify, and run the installer inside the app's prefix.
pub fn install(paths: &Paths, cfg: &Config, app: &App, id: &str) -> Result<i32> {
    crate::launch::refuse_root()?;
    let Some(r) = find(id)? else { return install_mono(paths, cfg, app) };
    let roots = roots_file(paths)?;
    let dir = paths.cache.join("redist");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(r.file);
    // aka.ms links always point at the newest build, so download every time.
    let tmp = dir.join(format!("{}.part", r.file));
    let effective = crate::update::download(r.url, &tmp)?;
    if !microsoft_host(&effective) {
        let _ = std::fs::remove_file(&tmp);
        return bail(format!("download ended on a non-Microsoft host ({effective}); refusing"));
    }
    let signer = match verify_authenticode(&tmp, &roots) {
        Ok(s) => s,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    std::fs::rename(&tmp, &file).ctx(|| format!("saving {}", file.display()))?;
    eprintln!("verified Authenticode signature: {signer}");
    eprintln!("installing {} into {}", r.description, app.wineprefix().display());
    let opts = Options { args: r.args.iter().map(|s| s.to_string()).collect(), wait_all: Some(true), ..Default::default() };
    launch(paths, cfg, app, &file, &opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes() {
        assert!(describe_exit(0).0 && describe_exit(3010).0 && describe_exit(1641).0 && describe_exit(1638).0);
        assert!(!describe_exit(1603).0 && !describe_exit(1602).0 && !describe_exit(42).0);
    }

    #[test]
    fn mono_version_and_hashes_from_appwiz() {
        let h1 = "e590b7d988a32d6aa4cf1d8aa3aa3d33766fdd4cf4c89c2dcc2095ecb28d066f";
        let h2 = "DF2DFC1665C2511882E7CABD56EAFD0C0A3D94E5A7E86F969277F6C189D418D3";
        let mut bin = b"\x00junk ".to_vec();
        bin.extend("wine-mono-11.3.0-x86.msi\0".encode_utf16().flat_map(u16::to_le_bytes));
        bin.extend(format!("\x01{h1}\x00{h2}\x00{}x\x00", &h1[..63]).as_bytes());
        let (v, hashes) = mono_expectation(&bin).unwrap();
        assert_eq!(v, "11.3.0");
        assert_eq!(hashes, vec![h1.to_string(), h2.to_ascii_lowercase()], "63-digit runs are not hashes");
        // A version with anything but digits and dots is refused (it becomes a URL and a file name).
        let mut bad = Vec::new();
        bad.extend("wine-mono-1/../x-x86.msi\0".encode_utf16().flat_map(u16::to_le_bytes));
        bad.extend(h1.as_bytes());
        assert_eq!(mono_expectation(&bad), None);
        assert_eq!(mono_expectation(h1.as_bytes()), None, "no version: nothing");
        // The real system Wine, when present.
        if let Ok(real) = std::fs::read("/usr/lib/wine/x86_64-windows/appwiz.cpl") {
            let (v, hashes) = mono_expectation(&real).expect("system appwiz.cpl");
            assert!(v.chars().next().is_some_and(|c| c.is_ascii_digit()) && !hashes.is_empty(), "{v} {hashes:?}");
        }
    }

    #[test]
    fn host_allowlist() {
        assert!(microsoft_host("https://download.visualstudio.microsoft.com/download/pr/x/VC_redist.x64.exe"));
        assert!(microsoft_host("https://microsoft.com/x"));
        assert!(!microsoft_host("https://microsoft.com.evil.example/x"));
        assert!(!microsoft_host("https://evilmicrosoft.com/x"));
        assert!(!microsoft_host("https://user@evil.example/x.microsoft.com"));
        assert!(!microsoft_host("http://download.microsoft.com/x"));
    }

    /// The embedded bundle holds exactly the pinned roots.
    #[test]
    fn bundle_matches_pinned_fingerprints() {
        if crate::util::which("openssl").is_none() {
            return;
        }
        let mut got = Vec::new();
        for block in MS_ROOTS_PEM.split_inclusive("-----END CERTIFICATE-----\n") {
            let mut c = Command::new("openssl")
                .args(["x509", "-noout", "-fingerprint", "-sha256"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            use std::io::Write;
            c.stdin.take().unwrap().write_all(block.as_bytes()).unwrap();
            let out = String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap();
            got.push(out.trim().rsplit('=').next().unwrap().replace(':', ""));
        }
        assert_eq!(got, MS_ROOT_SHA256);
    }

    #[test]
    fn rejects_unsigned_and_non_microsoft() {
        if crate::util::which("osslsigncode").is_none() {
            return;
        }
        let d = std::env::temp_dir().join(format!("wb-auth-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let roots = d.join("roots.pem");
        std::fs::write(&roots, MS_ROOTS_PEM).unwrap();
        // Wine's own PE files carry no Authenticode signature.
        let e = verify_authenticode(Path::new("/usr/lib/wine/x86_64-windows/cmd.exe"), &roots);
        std::fs::remove_dir_all(&d).unwrap();
        assert!(e.is_err());
    }
}
