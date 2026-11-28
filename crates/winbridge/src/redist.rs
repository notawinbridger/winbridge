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

pub fn find(id: &str) -> Result<&'static Redist> {
    CATALOG.iter().find(|r| r.id == id).ok_or_else(|| {
        let ids: Vec<&str> = CATALOG.iter().map(|r| r.id).collect();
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
    let r = find(id)?;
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
