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
use std::collections::BTreeSet;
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

/// Global `theme` values: `windows11` gives new and existing prefixes Windows 11 colours, flat menus and
/// a Segoe-UI-like font; `wine` leaves prefixes as Wine makes them (it does not undo `windows11`).
pub const THEMES: [&str; 2] = ["windows11", "wine"];
/// Bump when `windows11_reg` changes, so prefixes get the new values on their next run.
const WINDOWS11_REV: u32 = 1;
/// Fonts close to Windows 11's Segoe UI, best first; the first one installed on the host is used.
const UI_FONTS: [&str; 5] = ["Segoe UI", "Selawik", "Inter", "Noto Sans", "Open Sans"];

/// Registry file for the Windows 11 look. `font`: a host font for Segoe UI and dialogs (None: keep Wine's).
/// `aero`: the prefix has Wine's aero.msstyles, which draws controls flat like Windows 10/11.
pub fn windows11_reg(font: Option<&str>, aero: bool) -> String {
    // Windows 11 light palette (Fluent): Mica grey surfaces, light strokes, near-black text, accent #0067C0.
    const COLORS: [(&str, &str); 31] = [
        ("ActiveBorder", "229 229 229"), ("ActiveTitle", "243 243 243"), ("AppWorkSpace", "243 243 243"),
        ("Background", "0 84 153"), ("ButtonAlternateFace", "251 251 251"), ("ButtonDkShadow", "204 204 204"),
        ("ButtonFace", "249 249 249"), ("ButtonHilight", "255 255 255"), ("ButtonLight", "243 243 243"),
        ("ButtonShadow", "229 229 229"), ("ButtonText", "27 27 27"), ("GradientActiveTitle", "243 243 243"),
        ("GradientInactiveTitle", "249 249 249"), ("GrayText", "160 160 160"), ("Hilight", "0 103 192"),
        ("HilightText", "255 255 255"), ("HotTrackingColor", "0 103 192"), ("InactiveBorder", "243 243 243"),
        ("InactiveTitle", "249 249 249"), ("InactiveTitleText", "153 153 153"), ("InfoText", "27 27 27"),
        ("InfoWindow", "249 249 249"), ("Menu", "249 249 249"), ("MenuBar", "249 249 249"),
        ("MenuHilight", "0 103 192"), ("MenuText", "27 27 27"), ("Scrollbar", "243 243 243"),
        ("TitleText", "27 27 27"), ("Window", "255 255 255"), ("WindowFrame", "229 229 229"),
        ("WindowText", "27 27 27"),
    ];
    let mut s = String::from("Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Control Panel\\Colors]\r\n");
    for (k, v) in COLORS {
        s += &format!("\"{k}\"=\"{v}\"\r\n");
    }
    // Flat menus come with the aero theme (ThemeManager's FlatMenu only stores the pre-theme value).
    if aero {
        s += "\r\n[HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\ThemeManager]\r\n\"ThemeActive\"=\"1\"\r\n\"DllName\"=\"C:\\\\windows\\\\resources\\\\themes\\\\aero\\\\aero.msstyles\"\r\n\"ColorName\"=\"Blue\"\r\n\"SizeName\"=\"NormalSize\"\r\n";
    }
    if let Some(f) = font {
        if f != "Segoe UI" {
            // Programs that ask for Segoe UI by name get the stand-in instead of a random fallback.
            s += "\r\n[HKEY_CURRENT_USER\\Software\\Wine\\Fonts\\Replacements]\r\n";
            for n in ["Segoe UI", "Segoe UI Variable", "Segoe UI Variable Text", "Segoe UI Variable Display"] {
                s += &format!("\"{n}\"=\"{f}\"\r\n");
            }
        }
        // Dialogs ask for "MS Shell Dlg"; their layout is in dialog units, so it scales with the font.
        s += &format!(
            "\r\n[HKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows NT\\CurrentVersion\\FontSubstitutes]\r\n\"MS Shell Dlg\"=\"{f}\"\r\n\"MS Shell Dlg 2\"=\"{f}\"\r\n"
        );
    }
    s
}

/// The first of `UI_FONTS` among the families `fc-list : family` printed.
fn pick_ui_font(fc_list: &str) -> Option<&'static str> {
    let have: BTreeSet<&str> = fc_list.lines().flat_map(|l| l.split(',')).map(str::trim).collect();
    UI_FONTS.into_iter().find(|f| have.contains(f))
}

/// A small regular file's text. No link, FIFO or device: a program in the prefix could plant one.
fn read_marker(path: &Path) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut s = String::new();
    f.take(256).read_to_string(&mut s).ok()?;
    Some(s)
}

/// Give the prefix the global theme, once per theme revision and runtime version (a Wine update may
/// reset colours). Wine runtimes only: Proton prefixes belong to Proton. `tmp`: a private directory
/// for the registry file, which regedit reads from outside the prefix (the sandbox has no `Z:`).
/// `flush`: wait for the Wine server to save the registry, for a sandboxed run's own server. Only when
/// nothing else runs in the prefix: `wineserver -w` waits for every program in it.
pub fn apply_theme(rt: &Runtime, wineprefix: &Path, theme: &str, wine_debug: &str, flush: bool, tmp: &Path, log: &mut dyn std::io::Write) -> Result<()> {
    if theme != "windows11" || rt.kind != Kind::Wine {
        return Ok(());
    }
    let marker = wineprefix.join(".winbridge-theme");
    let stamp = format!("windows11 {WINDOWS11_REV} {} {}\n", rt.id, rt.version);
    if read_marker(&marker).is_some_and(|m| m == stamp) {
        return Ok(());
    }
    let fonts = Command::new("fc-list").args([":", "family"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let font = fonts.ok().and_then(|o| pick_ui_font(&String::from_utf8_lossy(&o.stdout)));
    let aero = wineprefix.join("drive_c/windows/resources/themes/aero/aero.msstyles").is_file();
    std::fs::create_dir_all(tmp)?;
    let reg = tmp.join(format!("theme-{}.reg", std::process::id()));
    std::fs::write(&reg, windows11_reg(font, aero))?;
    let mut env = base_env(rt, wineprefix, wine_debug);
    env.push(("WINEDLLOVERRIDES".into(), "winemenubuilder.exe=d;mshtml=d".into()));
    let out = Command::new(&rt.wine)
        .arg("regedit")
        .arg("/S")
        .arg(format!("\\\\?\\unix{}", reg.display()))
        .envs(env)
        .stdin(Stdio::null())
        .output();
    let _ = std::fs::remove_file(&reg);
    let out = out.ctx(|| format!("starting {}", rt.wine.display()))?;
    log.write_all(&out.stderr)?;
    if !out.status.success() {
        return bail(format!("regedit failed ({})", out.status));
    }
    // A sandboxed run starts its own wineserver, which reads the registry from disk: flush it first.
    // An unconfined run shares the running server, which already has the new values.
    if flush {
        wait_server(rt, wineprefix, wine_debug);
    }
    // O_NOFOLLOW: a sandboxed program can write in the prefix and could plant a link here.
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).custom_flags(libc::O_NOFOLLOW).open(&marker)?;
    std::io::Write::write_all(&mut f, stamp.as_bytes())?;
    writeln!(log, "theme windows11 applied (font {}, aero {aero})", font.unwrap_or("unchanged"))?;
    Ok(())
}

fn is_link_to(p: &Path, target: &Path) -> bool {
    std::fs::read_link(p).is_ok_and(|t| t == target)
}

/// `pfx` and `pfx/dosdevices` sit where a confined program can write; a symlink planted there
/// would aim the host-side changes of `ensure`/`prepare` somewhere else. Call before both.
pub fn check_links(wineprefix: &Path) -> Result<()> {
    for p in [wineprefix.to_path_buf(), wineprefix.join("dosdevices")] {
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            return bail(format!(
                "{} is a symbolic link; refusing to use it in a prefix (to move a prefix, link its parent folder instead)",
                p.display()
            ));
        }
    }
    Ok(())
}

/// Apply (or lift) the sandbox and map the program's directory. Idempotent; runs before every launch.
/// Returns the Windows path to start the program with.
pub fn prepare(wineprefix: &Path, exe: &Path, sandbox: bool) -> Result<String> {
    check_links(wineprefix)?;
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

    // Lossy conversion would name a different file (U+FFFD instead of the raw bytes).
    let text = |p: &Path| p.to_str().map(str::to_string).ok_or_else(|| format!("{} is not valid UTF-8; Wine cannot open it. Rename the file or folder", p.display()));
    // Programs inside drive_c are reachable as C:.
    if let Ok(rel) = exe.strip_prefix(&drive_c) {
        return Ok(format!("C:\\{}", text(rel)?.replace('/', "\\")));
    }
    if !sandbox {
        return Ok(format!("Z:{}", text(exe)?.replace('/', "\\")));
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
    let name = text(Path::new(exe.file_name().ok_or("program has no file name")?))?;
    Ok(format!("{}\\{}", APP_DRIVE.to_ascii_uppercase(), name))
}

/// Replace `drive_c/users/<user>/<Folder>` symlinks that lead into `$HOME` with plain folders.
fn unlink_home_folders(drive_c: &Path) -> Result<()> {
    // The prefix may hold links planted by a confined program: never follow one out of it.
    let real_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let users = drive_c.join("users");
    if !real_dir(drive_c) || !real_dir(&users) {
        return Ok(());
    }
    let Ok(rd) = std::fs::read_dir(&users) else { return Ok(()) };
    for user in rd.flatten() {
        if !user.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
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



    #[test]
    fn marker_read_refuses_links_and_fifos() {
        let d = fake_prefix();
        std::fs::write(d.join("real"), "windows11 1 x y\n").unwrap();
        assert_eq!(read_marker(&d.join("real")).as_deref(), Some("windows11 1 x y\n"));
        symlink(d.join("real"), d.join("link")).unwrap();
        assert_eq!(read_marker(&d.join("link")), None);
        let fifo = std::ffi::CString::new(d.join("fifo").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(read_marker(&d.join("fifo")), None, "a FIFO must not block the launch");
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }
    #[test]
    fn windows11_theme_registry() {
        assert_eq!(pick_ui_font("DejaVu Sans\nInter,Inter Light\nNoto Sans\n"), Some("Inter"));
        assert_eq!(pick_ui_font("Inter Display\nDejaVu Sans\n"), None, "only exact family names count");
        let r = windows11_reg(Some("Inter"), true);
        assert!(r.starts_with("Windows Registry Editor Version 5.00\r\n"));
        assert!(r.contains("\"Hilight\"=\"0 103 192\"\r\n") && !r.contains("FlatMenu"));
        assert!(r.contains("\"DllName\"=\"C:\\\\windows\\\\resources\\\\themes\\\\aero\\\\aero.msstyles\""));
        assert!(r.contains("\"Segoe UI\"=\"Inter\"") && r.contains("\"MS Shell Dlg 2\"=\"Inter\""));
        assert!(r.is_ascii() && !r.replace("\r\n", "").contains('\n'), "CRLF only");
        // No aero theme in the prefix: leave ThemeManager's theme alone. Segoe UI installed: no replacement.
        let r = windows11_reg(Some("Segoe UI"), false);
        assert!(!r.contains("DllName") && !r.contains("Replacements") && r.contains("\"MS Shell Dlg\"=\"Segoe UI\""));
        assert!(!windows11_reg(None, true).contains("FontSubstitutes"));
    }

    /// `wineserver -w` waits for every program in the prefix: an unconfined run sharing the prefix
    /// with a running program must not call it, or the launch blocks until that program exits.
    #[test]
    fn apply_theme_waits_for_the_server_only_when_flushing() {
        use std::os::unix::fs::PermissionsExt;
        let pfx = fake_prefix();
        let root = pfx.parent().unwrap().to_path_buf();
        let calls = root.join("calls");
        let tool = |name: &str| {
            let p = root.join(name);
            std::fs::write(&p, format!("#!/bin/sh\necho {name} \"$@\" >> '{}'\n", calls.display())).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let rt = Runtime {
            id: "wine-test".into(), kind: Kind::Wine, version: "1".into(), source: "test".into(), root: root.clone(),
            wine: tool("wine"), wineserver: tool("wineserver"), proton: None, builtin_dirs: vec![], arches: vec![],
        };
        let tmp = root.join("tmp dir");
        let calls_now = || std::fs::read_to_string(&calls).unwrap_or_default();
        apply_theme(&rt, &pfx, "windows11", "-all", false, &tmp, &mut Vec::new()).unwrap();
        let c = calls_now();
        assert!(c.starts_with("wine regedit /S \\\\?\\unix/") && !c.contains("wineserver"), "{c}");
        // Marker written: the next run does nothing.
        apply_theme(&rt, &pfx, "windows11", "-all", false, &tmp, &mut Vec::new()).unwrap();
        assert_eq!(calls_now(), c);
        std::fs::remove_file(pfx.join(".winbridge-theme")).unwrap();
        apply_theme(&rt, &pfx, "windows11", "-all", true, &tmp, &mut Vec::new()).unwrap();
        assert!(calls_now().ends_with("wineserver -w\n"), "{}", calls_now());
        std::fs::remove_dir_all(root).unwrap();
    }
    fn fake_prefix() -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("wb-prefix-test-{}-{n}", std::process::id()));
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
        // Non-UTF-8 names are refused instead of being turned into a path to some other file.
        use std::os::unix::ffi::OsStrExt;
        let bad = Path::new("/opt").join(std::ffi::OsStr::from_bytes(b"g\xffame.exe"));
        for sb in [true, false] {
            assert!(prepare(&pfx, &bad, sb).unwrap_err().to_string().contains("not valid UTF-8"));
        }
        std::fs::remove_dir_all(pfx.parent().unwrap()).unwrap();
    }

    /// A confined program can write any symlink into its prefix. The host-side
    /// cleanup must not follow one out of the prefix and replace the user's own
    /// symlinks (e.g. dotfiles in $HOME) with empty folders.
    #[test]
    fn planted_dosdevices_link_is_refused() {
        let pfx = fake_prefix();
        let elsewhere = pfx.parent().unwrap().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::remove_dir_all(pfx.join("dosdevices")).ok();
        symlink(&elsewhere, pfx.join("dosdevices")).unwrap();
        assert!(prepare(&pfx, Path::new("/opt/app/game.exe"), false).is_err());
        assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none(), "nothing written through the link");
    }

    #[test]
    fn home_folder_cleanup_does_not_follow_planted_links() {
        let pfx = fake_prefix();
        let outside = pfx.parent().unwrap().join("home");
        std::fs::create_dir_all(outside.join("real")).unwrap();
        symlink("/etc/hostname", outside.join(".bashrc")).unwrap();
        symlink(&outside, pfx.join("drive_c/users/evil")).unwrap();
        prepare(&pfx, Path::new("/opt/app/game.exe"), true).unwrap();
        let kept = std::fs::read_link(outside.join(".bashrc")).ok();
        // A planted `users` link is not followed either.
        std::fs::rename(pfx.join("drive_c/users"), pfx.join("drive_c/users.old")).unwrap();
        symlink(outside.join("real"), pfx.join("drive_c/users")).unwrap();
        std::fs::create_dir_all(outside.join("real/u")).unwrap();
        symlink("/etc/hostname", outside.join("real/u/link")).unwrap();
        prepare(&pfx, Path::new("/opt/app/game.exe"), true).unwrap();
        let kept2 = std::fs::read_link(outside.join("real/u/link")).ok();
        let linked = pfx.parent().unwrap().join("pfx-link");
        symlink(&pfx, &linked).unwrap();
        assert!(prepare(&linked, Path::new("/opt/app/game.exe"), true).is_err(), "a symlinked prefix is refused");
        std::fs::remove_dir_all(pfx.parent().unwrap()).unwrap();
        assert_eq!(kept.as_deref(), Some(Path::new("/etc/hostname")), "symlink outside the prefix was replaced");
        assert_eq!(kept2.as_deref(), Some(Path::new("/etc/hostname")), "followed a planted users link");
    }
}
