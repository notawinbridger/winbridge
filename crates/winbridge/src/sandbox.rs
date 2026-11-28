//! Optional confinement with bubblewrap (`bwrap`): Linux namespaces, so the
//! Windows program can no longer read `$HOME` or the rest of the system even
//! with direct Linux system calls.
//!
//! What the program sees inside:
//! - read-only: `/usr`, `/etc`, `/sys`, the runtime (if outside `/usr`), its own directory
//! - read-write: its WinBridge prefix only
//! - devices: GPU (`/dev/dri`, NVIDIA nodes), `/dev/ntsync`; nothing else from `/dev`
//! - display and audio sockets: X11 (`$DISPLAY`), Wayland, PipeWire, PulseAudio
//! - an empty, private `$HOME`, `/tmp` and `$XDG_RUNTIME_DIR` (tmpfs)
//! - no D-Bus, no other processes (own PID namespace), optionally no network
//!
//! Known gaps (documented in docs/security.md): an X11 connection lets a
//! program read other X11 windows' input; game controllers (`/dev/input`,
//! hidraw) are not passed through yet.

use crate::paths::home;
use crate::runtime::Runtime;
use crate::util::{bail, which, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn bwrap() -> Option<PathBuf> {
    which("bwrap")
}

/// True when bwrap exists and unprivileged user namespaces work on this kernel.
pub fn usable() -> bool {
    bwrap().is_some_and(|b| {
        Command::new(b)
            .args(["--unshare-all", "--ro-bind", "/", "/", "--", "/usr/bin/true"])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

pub struct Spec<'a> {
    pub runtime: &'a Runtime,
    /// WinBridge's directory for this app (`<data>/prefixes/<id>`), bound read-write.
    pub prefix_dir: &'a Path,
    /// Directory of the program when it lives outside the prefix (bound read-only).
    pub program_dir: Option<&'a Path>,
    pub network: bool,
    /// Pass game controllers through: /dev/input, /dev/hidraw*, udev's device database.
    pub controllers: bool,
    pub cwd: &'a Path,
}

fn push(v: &mut Vec<OsString>, items: &[&str]) {
    v.extend(items.iter().map(OsString::from));
}

fn push_paths(v: &mut Vec<OsString>, flag: &str, a: &Path, b: &Path) {
    v.push(flag.into());
    v.push(a.into());
    v.push(b.into());
}

/// bwrap arguments (everything before `--`).
pub fn args(spec: &Spec) -> Result<Vec<OsString>> {
    if spec.prefix_dir.starts_with("/usr") || spec.prefix_dir == Path::new("/") {
        return bail("refusing to sandbox with a prefix inside /usr");
    }
    let mut a: Vec<OsString> = Vec::new();
    // --new-session: no TIOCSTI keystroke injection into the calling terminal.
    push(&mut a, &["--die-with-parent", "--new-session", "--unshare-all"]);
    if spec.network {
        push(&mut a, &["--share-net"]);
    }
    push(&mut a, &["--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc", "--ro-bind", "/sys", "/sys"]);
    // Arch's /bin, /lib, /lib64, /sbin are symlinks into /usr; recreate them as such.
    for top in ["/bin", "/lib", "/lib64", "/sbin"] {
        let p = Path::new(top);
        if let Ok(t) = std::fs::read_link(p) {
            push_paths(&mut a, "--symlink", &t, p);
        } else if p.is_dir() {
            push_paths(&mut a, "--ro-bind", p, p);
        }
    }
    push(&mut a, &["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--dir", "/var/tmp"]);
    push(&mut a, &["--dev-bind-try", "/dev/dri", "/dev/dri", "--dev-bind-try", "/dev/ntsync", "/dev/ntsync"]);
    if let Ok(rd) = std::fs::read_dir("/dev") {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("nvidia") {
                push_paths(&mut a, "--dev-bind", &e.path(), &e.path());
            }
        }
    }

    if spec.controllers {
        push(&mut a, &["--dev-bind-try", "/dev/input", "/dev/input", "--ro-bind-try", "/run/udev", "/run/udev"]);
        if let Ok(rd) = std::fs::read_dir("/dev") {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("hidraw") {
                    push_paths(&mut a, "--dev-bind", &e.path(), &e.path());
                }
            }
        }
    }

    let h = home();
    a.push("--tmpfs".into());
    a.push(h.clone().into());
    for fonts in [h.join(".local/share/fonts"), h.join(".fonts")] {
        push_paths(&mut a, "--ro-bind-try", &fonts, &fonts);
    }
    let xauth = std::env::var_os("XAUTHORITY").map(PathBuf::from).unwrap_or_else(|| h.join(".Xauthority"));
    push_paths(&mut a, "--ro-bind-try", &xauth, &xauth);

    if let Some(display) = std::env::var("DISPLAY").ok().and_then(|d| d.strip_prefix(':').map(|n| n.split('.').next().unwrap_or("").to_string())) {
        if !display.is_empty() && display.chars().all(|c| c.is_ascii_digit()) {
            let sock = PathBuf::from(format!("/tmp/.X11-unix/X{display}"));
            push_paths(&mut a, "--bind-try", &sock, &sock);
        }
    }
    if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()) {
        a.push("--tmpfs".into());
        a.push(rt.clone().into());
        let mut socks = vec![rt.join("pipewire-0"), rt.join("pulse/native")];
        if let Some(w) = std::env::var_os("WAYLAND_DISPLAY") {
            let w = PathBuf::from(w);
            if w.components().count() == 1 {
                socks.push(rt.join(w));
            }
        }
        for s in socks {
            push_paths(&mut a, "--bind-try", &s, &s);
        }
    }

    if !spec.runtime.root.starts_with("/usr") {
        push_paths(&mut a, "--ro-bind", &spec.runtime.root, &spec.runtime.root);
        // Proton reads the Steam client path; give it read-only access.
        if spec.runtime.proton.is_some() {
            for s in crate::runtime::steam_roots().into_iter().take(1) {
                push_paths(&mut a, "--ro-bind-try", &s, &s);
            }
        }
    }
    if let Some(d) = spec.program_dir {
        push_paths(&mut a, "--ro-bind", d, d);
    }
    // Last, so it wins over the tmpfs $HOME it lives in.
    push_paths(&mut a, "--bind", spec.prefix_dir, spec.prefix_dir);
    a.push("--chdir".into());
    a.push(spec.cwd.into());
    Ok(a)
}

/// Wrap `program args...` in bwrap. Waiting for the prefix's other processes
/// has to happen inside the sandbox: its wineserver is private to it.
pub fn command(spec: &Spec, program: &Path, argv: &[String], wait_all: bool) -> Result<Command> {
    let b = bwrap().ok_or("bubblewrap (bwrap) is not installed: sudo pacman -S bubblewrap")?;
    let mut c = Command::new(b);
    c.args(args(spec)?);
    c.arg("--").arg("/bin/sh").arg("-c");
    c.arg(if wait_all { r#""$0" "$@"; rc=$?; "$WB_WINESERVER" -w; exit $rc"# } else { r#"exec "$0" "$@""# });
    c.arg(program).args(argv);
    c.env("WB_WINESERVER", &spec.runtime.wineserver);
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Kind;

    fn fake_rt() -> Runtime {
        Runtime {
            id: "wine-system".into(),
            kind: Kind::Wine,
            version: "test".into(),
            source: "test".into(),
            root: "/usr".into(),
            wine: "/usr/bin/wine".into(),
            wineserver: "/usr/bin/wineserver".into(),
            proton: None,
            builtin_dirs: vec![],
            arches: vec!["x86-64".into()],
        }
    }

    /// Run a Linux command with the same confinement a Windows program gets.
    fn inside(prefix: &Path, network: bool, script: &str) -> String {
        let rt = fake_rt();
        let spec = Spec { runtime: &rt, prefix_dir: prefix, program_dir: None, network, controllers: script.contains("CONTROLLERS"), cwd: prefix };
        let mut c = Command::new(bwrap().unwrap());
        c.args(args(&spec).unwrap()).args(["--", "/bin/sh", "-c", script]);
        let o = c.output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    }

    #[test]
    fn confinement_hides_home_and_network() {
        if !usable() {
            return;
        }
        let prefix = std::env::temp_dir().join(format!("wb-bwrap-{}", std::process::id()));
        std::fs::create_dir_all(&prefix).unwrap();
        let home = home();
        let out = inside(&prefix, false, &format!(
            "ls -A '{h}' | grep -vx -e .local -e .fonts -e .Xauthority | wc -l; touch '{p}/ok' && echo prefix-writable; touch /usr/x 2>/dev/null || echo usr-readonly; grep -c : /proc/net/dev; ls /proc | grep -c '^[0-9]'",
            h = home.display(),
            p = prefix.display()
        ));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "0", "home must look empty: {out}");
        assert_eq!(lines[1], "prefix-writable");
        assert_eq!(lines[2], "usr-readonly");
        assert_eq!(lines[3], "1", "only loopback without network: {out}");
        assert!(lines[4].parse::<u32>().unwrap() <= 5, "own PID namespace (host has hundreds): {out}");
        assert!(prefix.join("ok").exists());
        let net = inside(&prefix, true, "grep -c : /proc/net/dev");
        assert!(net.trim().parse::<u32>().unwrap() >= 1);
        std::fs::remove_dir_all(prefix).unwrap();
    }

    /// A graphical program must still reach the display: do a real X11 setup
    /// handshake and a Wayland socket connect from inside the sandbox (no window is shown).
    #[test]
    fn display_reachable_without_network() {
        if !usable() || std::env::var_os("DISPLAY").is_none() || !Path::new("/usr/bin/python3").exists() {
            return;
        }
        let prefix = std::env::temp_dir().join(format!("wb-bwrap-x-{}", std::process::id()));
        std::fs::create_dir_all(&prefix).unwrap();
        let script = r#"/usr/bin/python3 -I -c '
import os, socket
d = os.environ["DISPLAY"].lstrip(":").split(".")[0]
s = socket.socket(socket.AF_UNIX); s.connect("/tmp/.X11-unix/X" + d)
s.sendall(b"l\0\x0b\0\0\0\0\0\0\0\0\0")
print("x11", s.recv(1)[0])
w = os.environ.get("WAYLAND_DISPLAY")
if w:
    t = socket.socket(socket.AF_UNIX); t.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], w)); print("wayland ok")
'"#;
        let out = inside(&prefix, false, script);
        std::fs::remove_dir_all(&prefix).unwrap();
        assert!(out.contains("x11 1"), "X11 setup must succeed (1 = Success): {out}");
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            assert!(out.contains("wayland ok"), "{out}");
        }
    }

    #[test]
    fn controllers_only_when_enabled() {
        if !usable() || !Path::new("/dev/input").is_dir() {
            return;
        }
        let prefix = std::env::temp_dir().join(format!("wb-bwrap-c-{}", std::process::id()));
        std::fs::create_dir_all(&prefix).unwrap();
        let without = inside(&prefix, false, "ls /dev/input 2>/dev/null | wc -l");
        let with = inside(&prefix, false, "true CONTROLLERS; ls /dev/input | wc -l; test -d /run/udev && echo udev");
        std::fs::remove_dir_all(&prefix).unwrap();
        assert_eq!(without.trim(), "0", "no input devices by default: {without}");
        assert!(with.lines().next().unwrap().trim().parse::<u32>().unwrap() > 0, "{with}");
        assert!(with.contains("udev"), "{with}");
    }

    #[test]
    fn refuses_usr_prefix() {
        let rt = fake_rt();
        let spec = Spec { runtime: &rt, prefix_dir: Path::new("/usr/x"), program_dir: None, network: false, controllers: false, cwd: Path::new("/") };
        assert!(args(&spec).is_err());
    }
}
