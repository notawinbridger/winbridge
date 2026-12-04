//! System integration: doctor, kernel backups, restore, recovery, binfmt_misc.
//!
//! Everything that writes outside the user's home requires root and is only
//! done by explicit commands; nothing here runs implicitly.

use crate::util::{bail, human_size, is_root, sha256_file, Ctx, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const BACKUP_ROOT: &str = "/var/backups/winbridge-kernel-backup";
/// Generic template shipped with WinBridge.
pub const RECOVERY_TEMPLATE: &str = include_str!("../../../RECOVERY.md");
/// The machine-specific guide (filled-in copy of the template).
pub const MACHINE_GUIDE: &str = "/etc/winbridge/RECOVERY.md";

/// This machine's guide if it exists, otherwise the generic template.
pub fn recovery_guide() -> (String, bool) {
    match std::fs::read_to_string(MACHINE_GUIDE) {
        Ok(s) => (s, true),
        Err(_) => (RECOVERY_TEMPLATE.to_string(), false),
    }
}

pub const BINFMT_NAME: &str = "winbridge";
pub const BINFMT_PROC: &str = "/proc/sys/fs/binfmt_misc";
pub const BINFMT_CONF: &str = "/etc/binfmt.d/winbridge.conf";
/// systemd masks a vendor binfmt file when /etc holds a same-named symlink to /dev/null.
pub const WINE_MASK: &str = "/etc/binfmt.d/wine.conf";
pub const HANDLER: &str = "/usr/local/bin/winbridge-exec";

/// The binfmt_misc rule: match `MZ` at offset 0, hand the file to the handler.
/// No flags: no `C` (never take credentials from the binary), no `F` (so updating
/// the handler binary takes effect without re-registering).
pub fn binfmt_rule() -> String {
    format!(":{BINFMT_NAME}:M::MZ::{HANDLER}:")
}

// ---------------------------------------------------------------- doctor

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: String,
    /// `ok`, `warn`, `fail` or `info`.
    pub level: String,
    pub detail: String,
}

fn check(name: &str, level: &str, detail: impl Into<String>) -> Check {
    Check { name: name.into(), level: level.into(), detail: detail.into() }
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

pub fn binfmt_entries() -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Ok(rd) = std::fs::read_dir(BINFMT_PROC) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n == "register" || n == "status" {
                continue;
            }
            out.insert(n, std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    out
}

fn entry_field(body: &str, key: &str) -> Option<String> {
    body.lines().find_map(|l| l.strip_prefix(key).map(|v| v.trim().to_string()))
}

pub fn installed_kernels() -> Vec<(String, String)> {
    let mut v = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/usr/lib/modules") {
        for e in rd.flatten() {
            if let Ok(base) = std::fs::read_to_string(e.path().join("pkgbase")) {
                v.push((base.trim().to_string(), e.file_name().to_string_lossy().into_owned()));
            }
        }
    }
    v.sort();
    v
}

pub fn backups() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(BACKUP_ROOT)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.join("SHA256SUMS").exists()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

pub fn doctor(paths: &crate::paths::Paths) -> Vec<Check> {
    let mut c = Vec::new();
    let release = read("/proc/sys/kernel/osrelease").unwrap_or_default();
    c.push(check("kernel", "info", format!("running {}", release.trim())));
    let kernels = installed_kernels();
    let kl: Vec<String> = kernels.iter().map(|(b, v)| format!("{b} {v}")).collect();
    c.push(check(
        "fallback kernel",
        if kernels.len() >= 2 { "ok" } else { "warn" },
        if kernels.len() >= 2 { format!("installed: {}", kl.join(", ")) } else { format!("only one kernel installed ({})", kl.join(", ")) },
    ));
    c.push(if Path::new(MACHINE_GUIDE).exists() {
        check("recovery guide", "ok", MACHINE_GUIDE)
    } else {
        check("recovery guide", "warn", format!("no machine-specific guide; copy the template to {MACHINE_GUIDE} and fill it in (`winbridge recovery`)"))
    });
    let b = backups();
    c.push(match b.last() {
        Some(last) => check("kernel backup", "ok", format!("{} backup(s); latest {} (verify: sudo winbridge backup --verify)", b.len(), last.display())),
        None => check("kernel backup", "warn", format!("no backup in {BACKUP_ROOT}; create one with `sudo winbridge backup`")),
    });

    match read(&format!("{BINFMT_PROC}/status")) {
        None => c.push(check("binfmt_misc", "fail", "not mounted (systemd normally mounts it: proc-sys-fs-binfmt_misc.mount)")),
        Some(s) => {
            c.push(check("binfmt_misc", if s.trim() == "enabled" { "ok" } else { "warn" }, format!("{BINFMT_PROC} is {}", s.trim())));
            let entries = binfmt_entries();
            let mz: Vec<String> = entries
                .iter()
                .filter(|(_, body)| entry_field(body, "magic").is_some_and(|m| m.starts_with("4d5a")) && body.starts_with("enabled"))
                .map(|(n, body)| format!("{n} -> {}", entry_field(body, "interpreter").unwrap_or_default()))
                .collect();
            let ours = entries.get(BINFMT_NAME).is_some_and(|b| b.starts_with("enabled"));
            let level = if ours && mz.len() == 1 { "ok" } else if ours { "warn" } else { "info" };
            let detail = match (ours, mz.is_empty()) {
                (true, _) if mz.len() == 1 => "WinBridge handles ./program.exe".to_string(),
                (true, _) => format!("WinBridge registered, but other MZ handlers are also enabled: {}", mz.join("; ")),
                (false, true) => "no handler for Windows executables (`sudo winbridge integrate --enable`)".into(),
                (false, false) => format!("./program.exe goes to: {} (not WinBridge; `sudo winbridge integrate --enable`)", mz.join("; ")),
            };
            c.push(check("exe handler", level, detail));
        }
    }
    let (level, detail) = crate::kmod::doctor_check(&crate::kmod::facts());
    c.push(check("kernel module", level, detail));
    c.push(check(
        "handler binary",
        if crate::util::is_executable(Path::new(HANDLER)) { "ok" } else { "info" },
        if crate::util::is_executable(Path::new(HANDLER)) { format!("{HANDLER} present") } else { format!("{HANDLER} not installed (see README: Install)") },
    ));

    let rts = crate::runtime::discover(paths);
    if rts.is_empty() {
        c.push(check("runtimes", "fail", "no Wine or Proton found"));
    }
    for r in &rts {
        let missing = crate::runtime::missing_libraries(r);
        if missing.is_empty() {
            c.push(check("runtime", "ok", format!("{} {} ({}; {})", r.id, r.version, r.arches.join("+"), r.root.display())));
        } else {
            let critical = missing.iter().any(|(m, _)| m == "ntdll.so" || m == "wine" || m == "win32u.so");
            let list: Vec<String> = missing.iter().map(|(m, l)| format!("{m}: {l}")).collect();
            c.push(check(
                "runtime",
                if critical { "fail" } else { "warn" },
                format!("{} {}: missing system libraries ({})", r.id, r.version, list.join(", ")),
            ));
        }
    }
    let ntsync = Path::new("/dev/ntsync");
    c.push(check(
        "ntsync",
        if ntsync.exists() { "ok" } else { "info" },
        if ntsync.exists() { "/dev/ntsync present (fast Windows synchronization in Wine 10.15+)" } else { "/dev/ntsync missing (load the ntsync module for better game performance)" },
    ));
    let icds = std::fs::read_dir("/usr/share/vulkan/icd.d").map(|r| r.count()).unwrap_or(0);
    c.push(check("vulkan", if icds > 0 { "ok" } else { "warn" }, if icds > 0 { format!("{icds} Vulkan driver(s); DXVK/VKD3D usable") } else { "no Vulkan ICD; Proton's DXVK will not work".into() }));
    let bw = crate::sandbox::usable();
    c.push(check(
        "bubblewrap",
        if bw { "ok" } else { "info" },
        if bw { "usable: `winbridge configure <app> --isolation bwrap` confines programs" } else { "bwrap missing or user namespaces disabled; --isolation bwrap unavailable" },
    ));
    if let Ok(db) = crate::config::AppDb::load(paths) {
        let used: std::collections::HashSet<_> = db.apps.iter().map(|a| a.prefix.clone()).collect();
        let orphans: Vec<(PathBuf, u64)> = std::fs::read_dir(paths.prefixes())
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && !used.contains(p)).collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .map(|p| {
                let s = crate::util::dir_size(&p);
                (p, s)
            })
            .collect();
        if !orphans.is_empty() {
            let total: u64 = orphans.iter().map(|o| o.1).sum();
            let list: Vec<String> = orphans.iter().map(|(p, _)| p.display().to_string()).collect();
            c.push(check("unused prefixes", "warn", format!("{} not used by any app ({}): {}", orphans.len(), human_size(total), list.join(", "))));
        }
    }
    let mono = Path::new("/usr/share/wine/mono").is_dir();
    c.push(check("wine-mono", if mono { "ok" } else { "info" }, if mono { "installed" } else { "not installed; .NET programs need it (`sudo pacman -S wine-mono`)" }));
    if is_root() {
        c.push(check("user", "warn", "running as root; Windows programs are refused as root"));
    }
    for (n, p) in [("data dir", &paths.data), ("log dir", &paths.state)] {
        let ok = std::fs::create_dir_all(p).is_ok() && tempfile_ok(p);
        c.push(check(n, if ok { "ok" } else { "fail" }, p.display().to_string()));
    }
    c
}

fn tempfile_ok(dir: &Path) -> bool {
    let p = dir.join(format!(".wb-write-test-{}", std::process::id()));
    let ok = std::fs::write(&p, b"x").is_ok();
    let _ = std::fs::remove_file(&p);
    ok
}

// ---------------------------------------------------------------- backup

fn need_root(what: &str) -> Result<()> {
    if !is_root() {
        return bail(format!("{what} needs root: run `sudo winbridge {what}`"));
    }
    Ok(())
}

fn run_cp(src: &Path, dst: &Path) -> Result<()> {
    let st = Command::new("cp").arg("-a").arg("--").arg(src).arg(dst).status().ctx(|| "running cp")?;
    if !st.success() {
        return bail(format!("cp -a {} {} failed ({st})", src.display(), dst.display()));
    }
    Ok(())
}

/// Mount point of the EFI system partition, from /proc/self/mountinfo.
pub fn esp_mount() -> Option<PathBuf> {
    let info = read("/proc/self/mountinfo")?;
    for cand in ["/efi", "/boot/efi", "/boot"] {
        let hit = info.lines().any(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let sep = f.iter().position(|x| *x == "-");
            f.get(4) == Some(&cand) && sep.and_then(|s| f.get(s + 1)).is_some_and(|t| *t == "vfat")
        });
        if hit {
            return Some(PathBuf::from(cand));
        }
    }
    None
}

fn command_text(cmd: &str, args: &[&str]) -> String {
    match Command::new(cmd).args(args).output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
        Err(e) => format!("({cmd} unavailable: {e})\n"),
    }
}

fn walk_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let ft = e.file_type()?;
        if ft.is_dir() {
            walk_files(root, &e.path(), out)?;
        } else if ft.is_file() {
            out.push(e.path().strip_prefix(root).unwrap_or(&e.path()).to_path_buf());
        }
    }
    Ok(())
}

pub fn write_sums(dir: &Path) -> Result<usize> {
    let mut files = Vec::new();
    walk_files(dir, dir, &mut files)?;
    files.retain(|f| f != Path::new("SHA256SUMS"));
    files.sort();
    let mut out = String::new();
    for f in &files {
        out.push_str(&format!("{}  ./{}\n", sha256_file(&dir.join(f))?, f.display()));
    }
    std::fs::write(dir.join("SHA256SUMS"), out)?;
    Ok(files.len())
}

/// Verify `SHA256SUMS` (format of `sha256sum`). Returns (checked, problems).
pub fn verify(dir: &Path) -> Result<(usize, Vec<String>)> {
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).ctx(|| format!("reading {}/SHA256SUMS", dir.display()))?;
    let mut bad = Vec::new();
    let mut n = 0;
    for line in sums.lines().filter(|l| !l.is_empty()) {
        let Some((hash, name)) = line.split_once("  ") else {
            bad.push(format!("unparsable line: {line}"));
            continue;
        };
        let rel = Path::new(name.trim_start_matches("./"));
        if rel.is_absolute() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            bad.push(format!("unsafe path in SHA256SUMS: {name}"));
            continue;
        }
        n += 1;
        match sha256_file(&dir.join(rel)) {
            Ok(h) if h == hash => {}
            Ok(_) => bad.push(format!("checksum mismatch: {name}")),
            Err(e) => bad.push(format!("{name}: {e}")),
        }
    }
    Ok((n, bad))
}

/// Full backup of kernels, initramfs, modules, boot loader and its configuration.
pub fn backup_create() -> Result<PathBuf> {
    need_root("backup")?;
    let release = read("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string();
    let date = crate::util::file_time(crate::util::now());
    let mut dir = Path::new(BACKUP_ROOT).join(format!("{}-{release}", &date[..8]));
    let mut i = 2;
    while dir.exists() {
        dir = Path::new(BACKUP_ROOT).join(format!("{}-{release}-{i}", &date[..8]));
        i += 1;
    }
    for sub in ["boot", "efi", "etc", "modules", "packages", "info"] {
        std::fs::create_dir_all(dir.join(sub))?;
    }
    eprintln!("backing up to {}", dir.display());
    for e in std::fs::read_dir("/boot")?.flatten() {
        run_cp(&e.path(), &dir.join("boot"))?;
    }
    if let Some(esp) = esp_mount().filter(|e| e != Path::new("/boot")) {
        for e in std::fs::read_dir(&esp)?.flatten() {
            run_cp(&e.path(), &dir.join("efi"))?;
        }
    }
    let kernels = installed_kernels();
    for (_, ver) in &kernels {
        run_cp(&Path::new("/usr/lib/modules").join(ver), &dir.join("modules"))?;
    }
    for p in ["/etc/default/grub", "/etc/grub.d", "/etc/mkinitcpio.conf", "/etc/mkinitcpio.conf.d", "/etc/mkinitcpio.d", "/etc/fstab", "/etc/binfmt.d"] {
        if Path::new(p).exists() {
            run_cp(Path::new(p), &dir.join("etc"))?;
        }
    }
    // Signed package files of the installed kernels, if pacman still has them cached.
    for (base, _) in &kernels {
        let q = command_text("pacman", &["-Q", base]);
        if let Some(ver) = q.split_whitespace().nth(1) {
            for ext in ["", ".sig"] {
                let f = PathBuf::from(format!("/var/cache/pacman/pkg/{base}-{ver}-x86_64.pkg.tar.zst{ext}"));
                if f.exists() {
                    run_cp(&f, &dir.join("packages"))?;
                }
            }
        }
    }
    let info = dir.join("info");
    let uname = command_text("uname", &["-a"]);
    let files: [(&str, String); 10] = [
        ("uname.txt", uname),
        ("cmdline.txt", read("/proc/cmdline").unwrap_or_default()),
        ("pacman-Q.txt", command_text("pacman", &["-Q"])),
        ("efibootmgr-v.txt", command_text("efibootmgr", &["-v"])),
        ("lsblk.txt", command_text("lsblk", &["-o", "NAME,SIZE,FSTYPE,PARTTYPENAME,PARTUUID,UUID,LABEL,PARTLABEL,MOUNTPOINTS"])),
        ("blkid.txt", command_text("blkid", &[])),
        ("findmnt.txt", command_text("findmnt", &["-A"])),
        ("binfmt.txt", format!("{:#?}\n", binfmt_entries())),
        ("created.txt", crate::util::iso_time(crate::util::now()) + "\n"),
        ("kernels.txt", kernels.iter().map(|(b, v)| format!("{b} {v}\n")).collect()),
    ];
    for (name, body) in files {
        std::fs::write(info.join(name), body)?;
    }
    let cfg = Command::new("sh").arg("-c").arg("zcat /proc/config.gz").output();
    if let Ok(o) = cfg {
        std::fs::write(info.join("kernel-config.txt"), o.stdout)?;
    }
    std::fs::write(dir.join("RECOVERY.md"), recovery_guide().0)?;
    let n = write_sums(&dir)?;
    let (checked, bad) = verify(&dir)?;
    if !bad.is_empty() || checked != n {
        return bail(format!("backup written but verification failed: {}", bad.join("; ")));
    }
    eprintln!("{n} files, {}, verified", human_size(crate::util::dir_size(&dir)));
    Ok(dir)
}

// ---------------------------------------------------------------- restore

#[derive(Debug, Serialize)]
pub struct RestoreStep {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// What `restore` would copy for a given scope.
pub fn restore_plan(dir: &Path, scope: &str) -> Result<Vec<RestoreStep>> {
    let mut steps = Vec::new();
    let mut add = |from: PathBuf, to: &str| {
        if from.exists() {
            steps.push(RestoreStep { from, to: PathBuf::from(to) });
        }
    };
    let kernel = matches!(scope, "kernel" | "all");
    let grub = matches!(scope, "grub" | "all");
    let efi = matches!(scope, "efi" | "all");
    if !(kernel || grub || efi) {
        return bail(format!("unknown restore scope '{scope}' (use kernel, grub, efi or all)"));
    }
    if kernel {
        for e in std::fs::read_dir(dir.join("boot"))?.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with("vmlinuz-") || n.starts_with("initramfs-") || n.ends_with("-ucode.img") {
                add(e.path(), &format!("/boot/{n}"));
            }
        }
        for e in std::fs::read_dir(dir.join("modules"))?.flatten() {
            add(e.path(), &format!("/usr/lib/modules/{}", e.file_name().to_string_lossy()));
        }
    }
    if grub {
        add(dir.join("boot/grub/grub.cfg"), "/boot/grub/grub.cfg");
        add(dir.join("boot/grub/grubenv"), "/boot/grub/grubenv");
        add(dir.join("etc/grub"), "/etc/default/grub");
        add(dir.join("etc/grub.d"), "/etc/grub.d");
    }
    if efi {
        if let Some(esp) = esp_mount() {
            add(dir.join("efi/EFI"), &format!("{}/EFI", esp.display()));
        }
    }
    Ok(steps)
}

/// Restore files from a backup. Current files are first moved aside into
/// `<backup>/pre-restore-<time>/`, so a restore can itself be undone.
pub fn restore_apply(dir: &Path, steps: &[RestoreStep]) -> Result<PathBuf> {
    need_root("restore")?;
    let (n, bad) = verify(dir)?;
    if !bad.is_empty() {
        return bail(format!("backup failed verification ({} problems of {n} files); not restoring: {}", bad.len(), bad.join("; ")));
    }
    let aside = dir.join(format!("pre-restore-{}", crate::util::file_time(crate::util::now())));
    std::fs::create_dir_all(&aside)?;
    for s in steps {
        if s.to.exists() {
            let keep = aside.join(s.to.strip_prefix("/").unwrap_or(&s.to));
            std::fs::create_dir_all(keep.parent().unwrap_or(&aside))?;
            run_cp(&s.to, &keep)?;
            if s.to.is_dir() {
                std::fs::remove_dir_all(&s.to).ctx(|| format!("removing {}", s.to.display()))?;
            }
        }
        let parent = s.to.parent().ok_or("bad target")?;
        // cp -a SRC PARENT/ would keep SRC's name; copy to the exact target instead.
        let st = Command::new("cp").arg("-a").arg("-T").arg("--").arg(&s.from).arg(&s.to).status()?;
        if !st.success() {
            return bail(format!("copying {} to {} failed; previous files are in {}", s.from.display(), parent.display(), aside.display()));
        }
        eprintln!("restored {}", s.to.display());
    }
    let _ = Command::new("sync").status();
    Ok(aside)
}

// ---------------------------------------------------------------- binfmt integration

pub struct IntegrationStatus {
    pub registered: bool,
    pub persistent: bool,
    pub wine_masked: bool,
    pub handler_present: bool,
}

pub fn integration_status() -> IntegrationStatus {
    IntegrationStatus {
        registered: Path::new(BINFMT_PROC).join(BINFMT_NAME).exists(),
        persistent: Path::new(BINFMT_CONF).exists(),
        wine_masked: std::fs::read_link(WINE_MASK).is_ok_and(|t| t == Path::new("/dev/null")),
        handler_present: crate::util::is_executable(Path::new(HANDLER)),
    }
}

/// Register the handler now and at every boot. Wine's own `DOSWin` rule is
/// disabled (masked), because binfmt_misc gives the most recently registered
/// rule priority and systemd-binfmt loads `wine.conf` after `winbridge.conf`.
pub fn integrate_enable() -> Result<()> {
    need_root("integrate --enable")?;
    if !crate::util::is_executable(Path::new(HANDLER)) {
        return bail(format!("{HANDLER} is missing. Install WinBridge first (README: Install)"));
    }
    std::fs::create_dir_all("/etc/binfmt.d")?;
    std::fs::write(BINFMT_CONF, format!("# Windows PE executables -> WinBridge (remove this file to disable)\n{}\n", binfmt_rule()))?;
    match std::fs::symlink_metadata(WINE_MASK) {
        Err(_) => std::os::unix::fs::symlink("/dev/null", WINE_MASK)?,
        Ok(m) if m.file_type().is_symlink() => {}
        Ok(_) => return bail(format!("{WINE_MASK} is a real file (local Wine rule); refusing to replace it")),
    }
    let doswin = Path::new(BINFMT_PROC).join("DOSWin");
    if doswin.exists() {
        std::fs::write(&doswin, "-1").ctx(|| "unregistering DOSWin")?;
    }
    let ours = Path::new(BINFMT_PROC).join(BINFMT_NAME);
    if ours.exists() {
        std::fs::write(&ours, "-1")?;
    }
    let mut reg = std::fs::OpenOptions::new().write(true).open(Path::new(BINFMT_PROC).join("register"))?;
    reg.write_all(binfmt_rule().as_bytes()).ctx(|| "registering binfmt rule")?;
    Ok(())
}

/// Undo `integrate_enable`: unregister, delete our config, unmask and reload Wine's rule.
pub fn integrate_disable() -> Result<()> {
    need_root("integrate --disable")?;
    let ours = Path::new(BINFMT_PROC).join(BINFMT_NAME);
    if ours.exists() {
        std::fs::write(&ours, "-1")?;
    }
    if Path::new(BINFMT_CONF).exists() {
        std::fs::remove_file(BINFMT_CONF)?;
    }
    if std::fs::read_link(WINE_MASK).is_ok_and(|t| t == Path::new("/dev/null")) {
        std::fs::remove_file(WINE_MASK)?;
    }
    let _ = Command::new("systemctl").args(["restart", "systemd-binfmt.service"]).status();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_format() {
        assert_eq!(binfmt_rule(), ":winbridge:M::MZ::/usr/local/bin/winbridge-exec:");
    }

    #[test]
    fn sums_roundtrip_and_detect_tamper() {
        let d = std::env::temp_dir().join(format!("wb-sums-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::write(d.join("a/x"), b"1").unwrap();
        std::fs::write(d.join("y"), b"2").unwrap();
        assert_eq!(write_sums(&d).unwrap(), 2);
        assert_eq!(verify(&d).unwrap(), (2, vec![]));
        std::fs::write(d.join("y"), b"3").unwrap();
        assert_eq!(verify(&d).unwrap().1.len(), 1);
        std::fs::write(d.join("SHA256SUMS"), "00  ../etc/passwd\n").unwrap();
        assert!(verify(&d).unwrap().1[0].contains("unsafe"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn existing_backup_plan() {
        let Some(b) = backups().into_iter().next() else { return };
        let plan = restore_plan(&b, "kernel").unwrap();
        assert!(plan.iter().any(|s| s.to == Path::new("/boot/vmlinuz-linux")));
        assert!(restore_plan(&b, "bogus").is_err());
    }

    #[test]
    fn finds_esp() {
        // On this machine the ESP is /efi; elsewhere just make sure it doesn't panic.
        let _ = esp_mount();
    }
}
