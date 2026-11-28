//! Wine prefix creation and the drive/home-folder sandbox.
//!
//! Sandbox scope (be honest about it): removing `Z:` and the `$HOME` symlinks
//! stops Windows programs from browsing the Linux filesystem through normal
//! Windows APIs. It is NOT a security boundary: Windows code can still issue
//! Linux system calls directly. Real confinement needs a namespace sandbox
//! (see ROADMAP: bubblewrap isolation).

use crate::runtime::{Kind, Runtime};
use crate::util::{bail, Ctx, Result};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Drive letter WinBridge maps to the directory of a program outside `drive_c`.
pub const APP_DRIVE: &str = "w:";

pub fn exists(wineprefix: &Path) -> bool {
    wineprefix.join("system.reg").is_file()
}

/// Environment for any Wine process in this prefix.
pub fn base_env(rt: &Runtime, wineprefix: &Path, wine_debug: &str) -> Vec<(String, String)> {
    let mut env = vec![
        ("WINEPREFIX".to_string(), wineprefix.display().to_string()),
        ("WINEDEBUG".to_string(), wine_debug.to_string()),
    ];
    if rt.kind == Kind::Proton {
        // Proton keeps its prefix in $STEAM_COMPAT_DATA_PATH/pfx.
        let data = wineprefix.parent().unwrap_or(wineprefix);
        env.push(("STEAM_COMPAT_DATA_PATH".into(), data.display().to_string()));
        let client = crate::runtime::steam_roots().into_iter().next().unwrap_or_else(|| data.to_path_buf());
        env.push(("STEAM_COMPAT_CLIENT_INSTALL_PATH".into(), client.display().to_string()));
    }
    env
}

fn wine_mono_available(rt: &Runtime) -> bool {
    ["share/wine/mono", "files/share/wine/mono", "dist/share/wine/mono"].iter().any(|d| rt.root.join(d).is_dir())
        || Path::new("/usr/share/wine/mono").is_dir()
}

/// Create the prefix if it does not exist. Returns true when it was created now.
/// Copy-on-write clone (`cp --reflink=always`): works on btrfs/XFS, fails fast on ext4.
fn reflink_copy(from: &Path, to: &Path) -> bool {
    Command::new("cp")
        .args(["-a", "--reflink=always", "-T", "--"])
        .arg(from)
        .arg(to)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Clone a fresh prefix from the runtime's template if the filesystem can do it
/// for free (reflink). Returns true when the prefix now exists.
fn clone_from_template(template: &Path, wineprefix: &Path, log: &mut dyn std::io::Write) -> bool {
    if !exists(template) {
        return false;
    }
    if reflink_copy(template, wineprefix) && exists(wineprefix) {
        let _ = writeln!(log, "prefix cloned from template {} (reflink)", template.display());
        return true;
    }
    let _ = std::fs::remove_dir_all(wineprefix);
    false
}

/// After a successful `wineboot`, keep a pristine copy as the template, but only
/// as a reflink: on filesystems without reflinks a template would double the space.
fn make_template(template: &Path, wineprefix: &Path, log: &mut dyn std::io::Write) {
    let Some(dir) = template.parent() else { return };
    let marker = dir.join(".no-reflink");
    if exists(template) || marker.exists() || std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = dir.join(format!(".pfx-{}", std::process::id()));
    if reflink_copy(wineprefix, &tmp) && std::fs::rename(&tmp, template).is_ok() {
        let _ = writeln!(log, "saved prefix template {} (reflink)", template.display());
    } else {
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::write(&marker, b"filesystem does not support reflinks\n");
    }
}

pub fn ensure(rt: &Runtime, wineprefix: &Path, template: Option<&Path>, wine_debug: &str, log: &mut dyn std::io::Write) -> Result<bool> {
    if exists(wineprefix) {
        return Ok(false);
    }
    // Proton maintains its own prefix files (tracked_files); templates are for Wine only.
    let template = template.filter(|_| rt.kind == Kind::Wine);
    if let Some(t) = template {
        if let Some(parent) = wineprefix.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if clone_from_template(t, wineprefix, log) {
            return Ok(true);
        }
    }
    std::fs::create_dir_all(wineprefix).ctx(|| format!("creating {}", wineprefix.display()))?;
    let mut env = base_env(rt, wineprefix, wine_debug);
    // Without wine-mono/wine-gecko installed, wineboot pops up download dialogs; skip them.
    let mut overrides = vec!["winemenubuilder.exe=d", "mshtml=d"];
    if !wine_mono_available(rt) {
        overrides.push("mscoree=d");
    }
    env.push(("WINEDLLOVERRIDES".into(), overrides.join(";")));
    let mut cmd = match (&rt.kind, &rt.proton) {
        // shortcut: Proton has no "init prefix" verb; running a no-op built-in program makes it build one.
        (Kind::Proton, Some(p)) => {
            let mut c = Command::new(p);
            c.args(["run", "cmd.exe", "/c", "exit"]);
            c
        }
        _ => {
            let mut c = Command::new(&rt.wine);
            c.args(["wineboot", "--init"]);
            c
        }
    };
    writeln!(log, "creating prefix {} with {} {}", wineprefix.display(), rt.id, rt.version)?;
    let out = cmd.envs(env.iter().cloned()).stdin(Stdio::null()).output().ctx(|| format!("starting {}", rt.wine.display()))?;
    log.write_all(&out.stdout)?;
    log.write_all(&out.stderr)?;
    wait_server(rt, wineprefix, wine_debug);
    if !out.status.success() || !exists(wineprefix) {
        return bail(format!("prefix creation failed ({}); see the log", out.status));
    }
    if let Some(t) = template {
        make_template(t, wineprefix, log);
    }
    Ok(true)
}

/// Block until every process in the prefix has exited (`wineserver -w`).
pub fn wait_server(rt: &Runtime, wineprefix: &Path, wine_debug: &str) {
    let _ = Command::new(&rt.wineserver)
        .arg("-w")
        .envs(base_env(rt, wineprefix, wine_debug))
        .stdin(Stdio::null())
        .status();
}

/// Kill every process in the prefix (`wineserver -k`).
pub fn kill_server(rt: &Runtime, wineprefix: &Path) {
    let _ = Command::new(&rt.wineserver).arg("-k").envs(base_env(rt, wineprefix, "-all")).stdin(Stdio::null()).status();
}

fn is_link_to(p: &Path, target: &Path) -> bool {
    std::fs::read_link(p).is_ok_and(|t| t == target)
}

/// Apply (or lift) the sandbox and map the program's directory. Idempotent; runs before every launch.
/// Returns the Windows path to start the program with.
pub fn prepare(wineprefix: &Path, exe: &Path, sandbox: bool) -> Result<String> {
    let dosdev = wineprefix.join("dosdevices");
    let z = dosdev.join("z:");
    let drive_c = wineprefix.join("drive_c");
    if sandbox {
        if is_link_to(&z, Path::new("/")) {
            std::fs::remove_file(&z).ctx(|| format!("removing {}", z.display()))?;
        }
        unlink_home_folders(&drive_c)?;
    } else if std::fs::symlink_metadata(&z).is_err() {
        symlink("/", &z).ctx(|| format!("restoring {}", z.display()))?;
    }

    // Programs inside drive_c are reachable as C:.
    if let Ok(rel) = exe.strip_prefix(&drive_c) {
        return Ok(format!("C:\\{}", rel.display().to_string().replace('/', "\\")));
    }
    if !sandbox {
        return Ok(format!("Z:{}", exe.display().to_string().replace('/', "\\")));
    }
    let dir = exe.parent().ok_or("program has no parent directory")?;
    let w = dosdev.join(APP_DRIVE);
    match std::fs::symlink_metadata(&w) {
        Ok(m) if m.file_type().is_symlink() => {
            if !is_link_to(&w, dir) {
                std::fs::remove_file(&w)?;
                symlink(dir, &w)?;
            }
        }
        Ok(_) => return bail(format!("{} exists and is not a symlink; refusing to touch it", w.display())),
        Err(_) => symlink(dir, &w).ctx(|| format!("mapping {}", w.display()))?,
    }
    let name = exe.file_name().ok_or("program has no file name")?.to_string_lossy();
    Ok(format!("{}\\{}", APP_DRIVE.to_ascii_uppercase(), name))
}

/// Replace `drive_c/users/<user>/<Folder>` symlinks that lead into `$HOME` with plain folders.
fn unlink_home_folders(drive_c: &Path) -> Result<()> {
    let users = drive_c.join("users");
    let Ok(rd) = std::fs::read_dir(&users) else { return Ok(()) };
    for user in rd.flatten() {
        let Ok(items) = std::fs::read_dir(user.path()) else { continue };
        for item in items.flatten() {
            let p: PathBuf = item.path();
            let Ok(target) = std::fs::read_link(&p) else { continue };
            if target.is_absolute() && !target.starts_with(drive_c) {
                std::fs::remove_file(&p)?;
                std::fs::create_dir_all(&p)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_prefix() -> PathBuf {
        let root = std::env::temp_dir().join(format!("wb-prefix-test-{}-{}", std::process::id(), crate::util::now()));
        let pfx = root.join("pfx");
        std::fs::create_dir_all(pfx.join("dosdevices")).unwrap();
        std::fs::create_dir_all(pfx.join("drive_c/users/me")).unwrap();
        symlink("/", pfx.join("dosdevices/z:")).unwrap();
        symlink("../drive_c", pfx.join("dosdevices/c:")).unwrap();
        symlink(std::env::temp_dir(), pfx.join("drive_c/users/me/Documents")).unwrap();
        pfx
    }

    #[test]
    fn sandbox_removes_z_and_home_links_and_maps_app_dir() {
        let pfx = fake_prefix();
        let exe = Path::new("/opt/some app/game.exe");
        assert_eq!(prepare(&pfx, exe, true).unwrap(), "W:\\game.exe");
        assert!(std::fs::symlink_metadata(pfx.join("dosdevices/z:")).is_err());
        assert_eq!(std::fs::read_link(pfx.join("dosdevices/w:")).unwrap(), Path::new("/opt/some app"));
        assert!(pfx.join("drive_c/users/me/Documents").is_dir());
        assert!(std::fs::symlink_metadata(pfx.join("drive_c/users/me/Documents")).unwrap().is_dir());
        // Lifting the sandbox brings Z: back and uses it.
        assert_eq!(prepare(&pfx, exe, false).unwrap(), "Z:\\opt\\some app\\game.exe");
        assert!(is_link_to(&pfx.join("dosdevices/z:"), Path::new("/")));
        let inside = pfx.join("drive_c/Program Files/App/app.exe");
        assert_eq!(prepare(&pfx, &inside, true).unwrap(), "C:\\Program Files\\App\\app.exe");
        std::fs::remove_dir_all(pfx.parent().unwrap()).unwrap();
    }
}
