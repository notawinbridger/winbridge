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
    sort_newest_last(&mut v);
    v
}

/// Newest last. Names start with the date, but within one day they sort by kernel release and
/// suffix (`-6.18…` before `-7.3…`, `-10` before `-2`), so the creation time recorded in
/// `info/created.txt` (ISO 8601, sortable) decides there.
fn sort_newest_last(v: &mut [PathBuf]) {
    v.sort_by_cached_key(|p| {
        let day: String = p.file_name().map(|n| n.to_string_lossy().chars().take(8).collect()).unwrap_or_default();
        let created = std::fs::read_to_string(p.join("info/created.txt")).unwrap_or_default().trim().to_string();
        (day, created, p.clone())
    });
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
    // `kmod install --apply` requires a backup of the running kernel; an older one does not count.
    let mine = crate::kmod::backups_for(release.trim());
    c.push(match (mine.last(), b.last()) {
        (Some(last), _) => check("kernel backup", "ok", format!("{} backup(s); latest of the running kernel {} (verify: sudo winbridge backup --verify)", b.len(), last.display())),
        (None, Some(last)) => check(
            "kernel backup",
            "warn",
            format!("{} backup(s), none of the running kernel {} (latest {}); create one with `sudo winbridge backup`", b.len(), release.trim(), last.display()),
        ),
        (None, None) => check("kernel backup", "warn", format!("no backup in {BACKUP_ROOT}; create one with `sudo winbridge backup`")),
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
    if let Err(e) = crate::config::Config::load(paths) {
        c.push(check("config", "fail", e.to_string()));
    }
    let db = crate::config::AppDb::load(paths);
    if let Err(e) = &db {
        c.push(check("app database", "fail", e.to_string()));
    }
    if let Ok(db) = db {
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
    c.push(check("wine-mono", if mono { "ok" } else { "info" }, if mono { "installed" } else { "not installed system-wide; .NET programs need it: `winbridge redist install <app> mono`" }));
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

/// What `restore` would copy for a given scope. Fails when nothing would be copied.
pub fn restore_plan(dir: &Path, scope: &str) -> Result<Vec<RestoreStep>> {
    restore_plan_for(dir, scope, esp_mount().as_deref())
}

fn restore_plan_for(dir: &Path, scope: &str, esp: Option<&Path>) -> Result<Vec<RestoreStep>> {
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
        let ctx = |sub: &str| format!("reading {} (not a winbridge backup?)", dir.join(sub).display());
        for e in std::fs::read_dir(dir.join("boot")).ctx(|| ctx("boot"))?.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with("vmlinuz-") || n.starts_with("initramfs-") || n.ends_with("-ucode.img") {
                add(e.path(), &format!("/boot/{n}"));
            }
        }
        for e in std::fs::read_dir(dir.join("modules")).ctx(|| ctx("modules"))?.flatten() {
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
        if let Some(esp) = esp {
            // With the ESP mounted at /boot, `backup` saved it under boot/ (efi/ stays empty).
            let saved = dir.join("efi");
            let src = if esp == Path::new("/boot") && !saved.join("EFI").exists() { dir.join("boot") } else { saved };
            // EFI/: boot loaders (and UKIs in EFI/Linux); loader/: systemd-boot's configuration and entries.
            for sub in ["EFI", "loader"] {
                add(src.join(sub), &format!("{}/{sub}", esp.display()));
            }
        }
    }
    if steps.is_empty() {
        let why = if efi && esp.is_none() { " (no EFI system partition mounted at /efi, /boot/efi or /boot)" } else { "" };
        return bail(format!("nothing to restore for scope '{scope}' from {}{why}", dir.display()));
    }
    Ok(steps)
}

/// A restore as root copies files with their owners and modes into /boot and /usr/lib/modules,
/// so the backup must not be writable by anyone but root (else its contents could change after
/// `verify` and become the next boot's kernel).
fn check_trusted(dir: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(dir).ctx(|| format!("reading {}", dir.display()))?;
    if m.uid() != 0 || m.mode() & 0o022 != 0 {
        return bail(format!("{} must be owned by root and not writable by group or others; not restoring from it", dir.display()));
    }
    Ok(())
}

/// Regular files the steps would copy that SHA256SUMS does not list, so `verify` never checked them.
fn unlisted(dir: &Path, steps: &[RestoreStep]) -> Result<Vec<PathBuf>> {
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).ctx(|| format!("reading {}/SHA256SUMS", dir.display()))?;
    let listed: std::collections::HashSet<&Path> =
        sums.lines().filter_map(|l| l.split_once("  ")).map(|(_, n)| Path::new(n.trim_start_matches("./"))).collect();
    let mut files = Vec::new();
    for s in steps {
        if std::fs::symlink_metadata(&s.from).ctx(|| format!("reading {}", s.from.display()))?.is_dir() {
            walk_files(dir, &s.from, &mut files)?;
        } else {
            files.push(s.from.strip_prefix(dir).unwrap_or(&s.from).to_path_buf());
        }
    }
    files.retain(|f| !listed.contains(f.as_path()));
    Ok(files)
}

/// Remove a file, symlink or directory tree (not following symlinks); missing is fine.
fn remove_any(p: &Path) -> Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p).ctx(|| format!("removing {}", p.display())),
        Ok(_) => std::fs::remove_file(p).ctx(|| format!("removing {}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", p.display()).into()),
    }
}

fn beside(to: &Path, suffix: &str) -> Result<PathBuf> {
    let (Some(parent), Some(name)) = (to.parent(), to.file_name()) else { return bail(format!("bad target {}", to.display())) };
    let mut n = name.to_os_string();
    n.push(suffix);
    Ok(parent.join(n))
}

/// Replace every `to` with a copy of its `from`, in two phases so a failure never leaves a
/// mixed set (old kernel + new initramfs) or a half-written file:
/// 1. copy each `from` next to its target; if any copy fails (e.g. a full /boot), delete the
///    copies and change nothing;
/// 2. flush to disk (the ESP is vfat, without a journal), then rename the copies into place.
///    A directory target is renamed aside first and deleted only at the end, so a crash never
///    leaves it missing. Prints each restored target.
fn replace_all(pairs: &[(&Path, &Path)]) -> Result<()> {
    let mut staged: Vec<PathBuf> = Vec::new();
    let unstage = |staged: &[PathBuf]| staged.iter().for_each(|t| { let _ = remove_any(t); });
    for (from, to) in pairs {
        let tmp = beside(to, ".winbridge-restore")?;
        remove_any(&tmp)?;
        let st = Command::new("cp").arg("-a").arg("-T").arg("--").arg(from).arg(&tmp).status();
        if !st.as_ref().is_ok_and(|s| s.success()) {
            let _ = remove_any(&tmp);
            unstage(&staged);
            return bail(format!("copying {} to {} failed ({st:?}); nothing was changed", from.display(), tmp.display()));
        }
        staged.push(tmp);
    }
    let _ = Command::new("sync").status();
    let mut done: Vec<String> = Vec::new();
    let mut old: Vec<PathBuf> = Vec::new();
    for (i, ((_, to), tmp)) in pairs.iter().zip(&staged).enumerate() {
        // rename() replaces a file or symlink (never following it) but not a directory.
        let r: Result<()> = if std::fs::symlink_metadata(to).is_ok_and(|m| m.is_dir() || tmp.is_dir()) {
            beside(to, ".winbridge-old").and_then(|o| {
                remove_any(&o)?;
                std::fs::rename(to, &o).ctx(|| format!("renaming {} aside", to.display()))?;
                if let Err(e) = std::fs::rename(tmp, to) {
                    let _ = std::fs::rename(&o, to);
                    return bail(format!("renaming {} to {}: {e}", tmp.display(), to.display()));
                }
                old.push(o);
                Ok(())
            })
        } else {
            std::fs::rename(tmp, to).ctx(|| format!("renaming {} to {}", tmp.display(), to.display()))
        };
        if let Err(e) = r {
            unstage(&staged[i..]);
            let done = if done.is_empty() { "none".to_string() } else { done.join(", ") };
            return bail(format!("{e}\nalready restored: {done}"));
        }
        eprintln!("restored {}", to.display());
        done.push(to.display().to_string());
    }
    let _ = Command::new("sync").status();
    for o in old {
        if let Err(e) = remove_any(&o) {
            eprintln!("warning: could not remove the replaced copy: {e}");
        }
    }
    Ok(())
}

/// Restore files from a backup. Current files are first moved aside into
/// `<backup>/pre-restore-<time>/`, so a restore can itself be undone.
pub fn restore_apply(dir: &Path, steps: &[RestoreStep]) -> Result<PathBuf> {
    need_root("restore")?;
    check_trusted(dir)?;
    let (n, bad) = verify(dir)?;
    if !bad.is_empty() {
        return bail(format!("backup failed verification ({} problems of {n} files); not restoring: {}", bad.len(), bad.join("; ")));
    }
    let extra = unlisted(dir, steps)?;
    if !extra.is_empty() {
        let list: Vec<String> = extra.iter().take(5).map(|p| p.display().to_string()).collect();
        return bail(format!("{} file(s) to restore are not covered by SHA256SUMS, so they were never verified; not restoring: {}", extra.len(), list.join(", ")));
    }
    let aside = dir.join(format!("pre-restore-{}", crate::util::file_time(crate::util::now())));
    // create_dir, not create_dir_all: never reuse (or follow a symlink planted at) an existing path.
    std::fs::create_dir(&aside).ctx(|| format!("creating {}", aside.display()))?;
    // Save every current target before the first one is replaced, so running out of space while
    // saving leaves the system as it was.
    for s in steps {
        if std::fs::symlink_metadata(&s.to).is_ok() {
            let keep = aside.join(s.to.strip_prefix("/").unwrap_or(&s.to));
            std::fs::create_dir_all(keep.parent().unwrap_or(&aside))?;
            run_cp(&s.to, &keep).map_err(|e| format!("{e}\nnothing was restored; partial copies are in {}", aside.display()))?;
        }
    }
    let pairs: Vec<(&Path, &Path)> = steps.iter().map(|s| (s.from.as_path(), s.to.as_path())).collect();
    replace_all(&pairs).map_err(|e| format!("{e}\nprevious files are in {}", aside.display()))?;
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
    // Every refusal comes before the first change.
    let register = Path::new(BINFMT_PROC).join("register");
    if !register.exists() {
        return bail(format!("{} is missing: binfmt_misc is not mounted (proc-sys-fs-binfmt_misc.mount); nothing changed", register.display()));
    }
    let need_mask = wine_mask_needed(Path::new(WINE_MASK))?;
    let ours = Path::new(BINFMT_PROC).join(BINFMT_NAME);
    if ours.exists() {
        std::fs::write(&ours, "-1")?;
    }
    let mut reg = std::fs::OpenOptions::new().write(true).open(&register)?;
    reg.write_all(binfmt_rule().as_bytes()).ctx(|| "registering binfmt rule")?;
    // The boot-time files only once registration worked: a rule the kernel refuses must not
    // also mask Wine's rule at the next boot.
    std::fs::create_dir_all("/etc/binfmt.d")?;
    std::fs::write(BINFMT_CONF, format!("# Windows PE executables -> WinBridge (remove this file to disable)\n{}\n", binfmt_rule()))?;
    if need_mask {
        std::os::unix::fs::symlink("/dev/null", WINE_MASK).ctx(|| format!("creating {WINE_MASK}"))?;
    }
    // Only after ours is registered: a failed registration leaves Wine's rule handling ./program.exe.
    let doswin = Path::new(BINFMT_PROC).join("DOSWin");
    if doswin.exists() {
        std::fs::write(&doswin, "-1").ctx(|| "unregistering DOSWin")?;
    }
    Ok(())
}

/// Whether `mask` (Wine's binfmt.d file name in /etc) still has to be created as a symlink to
/// /dev/null. Anything else there would be loaded by systemd-binfmt after winbridge.conf at boot,
/// and the last registered MZ rule wins, so it is refused rather than accepted silently.
fn wine_mask_needed(mask: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(mask) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(format!("{}: {e}", mask.display()).into()),
        Ok(m) if m.file_type().is_symlink() => match std::fs::read_link(mask)? {
            t if t == Path::new("/dev/null") => Ok(false),
            t => bail(format!("{} is a symlink to {}, not /dev/null: Wine's rule would win again at boot; refusing to replace it", mask.display(), t.display())),
        },
        Ok(_) => bail(format!("{} is a real file (local Wine rule); refusing to replace it", mask.display())),
    }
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

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wb-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn backups_sort_by_creation_within_a_day() {
        let d = tmp("order");
        // Same day: the lts backup was made later but its name sorts first.
        for (name, created) in [("20261204-7.3.6-arch1-2", "2026-12-04T08:00:00Z"), ("20261204-6.18.66-1-lts", "2026-12-04T09:00:00Z"), ("20261128-7.3.6-arch1-1", "2026-11-28T23:00:00Z")] {
            std::fs::create_dir_all(d.join(name).join("info")).unwrap();
            std::fs::write(d.join(name).join("info/created.txt"), format!("{created}\n")).unwrap();
        }
        let mut v: Vec<PathBuf> = ["20261204-7.3.6-arch1-2", "20261128-7.3.6-arch1-1", "20261204-6.18.66-1-lts"].iter().map(|n| d.join(n)).collect();
        sort_newest_last(&mut v);
        let names: Vec<_> = v.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["20261128-7.3.6-arch1-1", "20261204-7.3.6-arch1-2", "20261204-6.18.66-1-lts"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn wine_mask_must_point_to_dev_null() {
        let d = tmp("mask");
        let m = d.join("wine.conf");
        assert!(wine_mask_needed(&m).unwrap());
        std::os::unix::fs::symlink("/dev/null", &m).unwrap();
        assert!(!wine_mask_needed(&m).unwrap());
        std::fs::remove_file(&m).unwrap();
        // A symlink elsewhere is still loaded by systemd-binfmt, after winbridge.conf.
        std::os::unix::fs::symlink("/usr/lib/binfmt.d/wine.conf", &m).unwrap();
        assert!(wine_mask_needed(&m).unwrap_err().to_string().contains("not /dev/null"));
        std::fs::remove_file(&m).unwrap();
        std::fs::write(&m, ":DOSWin:M::MZ::/usr/bin/wine:\n").unwrap();
        assert!(wine_mask_needed(&m).unwrap_err().to_string().contains("real file"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn efi_scope_finds_esp_saved_under_boot() {
        let d = tmp("efi");
        std::fs::create_dir_all(d.join("boot/EFI/systemd")).unwrap();
        std::fs::create_dir_all(d.join("boot/loader/entries")).unwrap();
        std::fs::create_dir_all(d.join("efi")).unwrap();
        // ESP mounted at /boot: backup copied it into boot/, efi/ is empty.
        let plan = restore_plan_for(&d, "efi", Some(Path::new("/boot"))).unwrap();
        let to: Vec<_> = plan.iter().map(|s| s.to.clone()).collect();
        assert_eq!(to, [PathBuf::from("/boot/EFI"), PathBuf::from("/boot/loader")]);
        assert_eq!(plan[0].from, d.join("boot/EFI"));
        // ESP at /efi with nothing saved, or no ESP at all: nothing to do is an error, not "restored".
        assert!(restore_plan_for(&d, "efi", Some(Path::new("/efi"))).unwrap_err().to_string().contains("nothing to restore"));
        assert!(restore_plan_for(&d, "efi", None).unwrap_err().to_string().contains("no EFI system partition"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn restore_refuses_unlisted_files_and_untrusted_dirs() {
        let d = tmp("unlisted");
        std::fs::create_dir_all(d.join("boot")).unwrap();
        std::fs::create_dir_all(d.join("modules/7.3.6-arch1-2/kernel")).unwrap();
        std::fs::write(d.join("boot/vmlinuz-linux"), b"k").unwrap();
        std::fs::write(d.join("modules/7.3.6-arch1-2/kernel/a.ko"), b"m").unwrap();
        write_sums(&d).unwrap();
        let steps = restore_plan_for(&d, "kernel", None).unwrap();
        assert!(unlisted(&d, &steps).unwrap().is_empty());
        // Added after the checksums were written: verify() alone still passes.
        std::fs::write(d.join("modules/7.3.6-arch1-2/kernel/evil.ko"), b"x").unwrap();
        assert_eq!(verify(&d).unwrap().1, Vec::<String>::new());
        assert_eq!(unlisted(&d, &steps).unwrap(), [PathBuf::from("modules/7.3.6-arch1-2/kernel/evil.ko")]);
        // An empty SHA256SUMS verifies "0 files" but covers nothing.
        std::fs::write(d.join("SHA256SUMS"), "").unwrap();
        assert_eq!(unlisted(&d, &steps).unwrap().len(), 3);
        // Owned by the test user, so a root restore from it is refused; / is root-owned 755.
        if !is_root() {
            assert!(check_trusted(&d).unwrap_err().to_string().contains("owned by root"));
        }
        assert!(check_trusted(Path::new("/")).is_ok());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn replace_all_swaps_files_and_dirs_without_leftovers() {
        let d = tmp("replace");
        std::fs::write(d.join("new"), b"new").unwrap();
        std::fs::write(d.join("target"), b"old").unwrap();
        replace_all(&[(&d.join("new"), &d.join("target"))]).unwrap();
        assert_eq!(std::fs::read(d.join("target")).unwrap(), b"new");
        std::fs::create_dir_all(d.join("newdir/sub")).unwrap();
        std::fs::write(d.join("newdir/sub/f"), b"1").unwrap();
        std::fs::create_dir_all(d.join("dir")).unwrap();
        std::fs::write(d.join("dir/stale"), b"0").unwrap();
        replace_all(&[(&d.join("newdir"), &d.join("dir"))]).unwrap();
        assert!(d.join("dir/sub/f").is_file() && !d.join("dir/stale").exists());
        // A target that is a symlink is replaced, never written through.
        std::fs::write(d.join("victim"), b"keep").unwrap();
        std::os::unix::fs::symlink(d.join("victim"), d.join("link")).unwrap();
        replace_all(&[(&d.join("new"), &d.join("link"))]).unwrap();
        assert_eq!(std::fs::read(d.join("victim")).unwrap(), b"keep");
        // A failed copy leaves the target as it was.
        assert!(replace_all(&[(&d.join("missing"), &d.join("target"))]).is_err());
        assert_eq!(std::fs::read(d.join("target")).unwrap(), b"new");
        let names: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        assert!(!names.iter().any(|n| n.ends_with(".winbridge-restore") || n.ends_with(".winbridge-old")), "{names:?}");
        // One failed copy changes nothing, even when earlier copies succeeded.
        std::fs::write(d.join("a"), b"old-a").unwrap();
        assert!(replace_all(&[(&d.join("new"), &d.join("a")), (&d.join("missing"), &d.join("target"))]).is_err());
        assert_eq!(std::fs::read(d.join("a")).unwrap(), b"old-a");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn finds_esp() {
        // On this machine the ESP is /efi; elsewhere just make sure it doesn't panic.
        let _ = esp_mount();
    }
}
