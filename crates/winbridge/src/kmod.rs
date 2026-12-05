//! Optional out-of-tree kernel module `winbridge_binfmt` (source in `kmod/`),
//! installed through DKMS.
//!
//! The module recognises PE executables, DLLs and `.msi` packages at `execve`
//! and runs `winbridge-exec <program> <args>`, the same argument list as the
//! binfmt_misc rule. The binfmt_misc rule stays registered as the fallback.
//!
//! `install`/`remove` build a plan (a list of [`Step`]s) from the current
//! system state with a pure function, print it, and only execute it with
//! `--apply` as root.

use crate::util::{bail, is_root, Ctx, Result};
use serde::Serialize;
use std::fmt;
use std::path::Path;
use std::process::Command;

pub const MODULE: &str = "winbridge_binfmt";
pub const PACKAGE: &str = "winbridge-binfmt";
/// Must match `PACKAGE_VERSION` in `kmod/dkms.conf` (checked by a test).
pub const VERSION: &str = "0.10.0";
/// DKMS source tree convention: `/usr/src/<module>-<module-version>/` (dkms(8), `add`).
pub const SRC_DIR: &str = "/usr/src/winbridge-binfmt-0.10.0";
pub const AUTOLOAD: &str = "/etc/modules-load.d/winbridge.conf";
pub const SYS_MODULE: &str = "/sys/module/winbridge_binfmt";
pub const INTERPRETER_PARAM: &str = "/sys/module/winbridge_binfmt/parameters/interpreter";
const LOCKDOWN: &str = "/sys/kernel/security/lockdown";
const SIG_ENFORCE: &str = "/sys/module/module/parameters/sig_enforce";
const TAINTED: &str = "/proc/sys/kernel/tainted";
const SECURE_BOOT: &str = "/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// Module sources embedded at build time, written to [`SRC_DIR`] by `install`.
pub const SOURCES: [(&str, &str); 4] = [
    ("winbridge_binfmt.c", include_str!("../../../kmod/winbridge_binfmt.c")),
    ("wb_pe.h", include_str!("../../../kmod/wb_pe.h")),
    ("Makefile", include_str!("../../../kmod/Makefile")),
    ("dkms.conf", include_str!("../../../kmod/dkms.conf")),
];

pub fn autoload_text() -> String {
    format!("# Load WinBridge's PE/MSI binfmt handler at boot (remove with `winbridge kmod remove --apply`)\n{MODULE}\n")
}

/// Marker in the one-line files created so the crate compiles before `kmod/` exists.
const PLACEHOLDER: &str = "WINBRIDGE-PLACEHOLDER";

/// An empty file or a build placeholder instead of real module source.
pub fn is_placeholder(text: &str) -> bool {
    text.trim().is_empty() || text.contains(PLACEHOLDER)
}

// ---------------------------------------------------------------- dkms status

/// One line of `dkms status` (dkms 3.4.5, `do_status`/`do_status_weak` in /usr/bin/dkms):
/// `m/v: added`, `m/v: broken`, `m/v, kver, arch: built|installed[ (note)...]`,
/// `m, v, kver, arch: installed-weak from kver2`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DkmsEntry {
    pub module: String,
    pub version: String,
    pub kernel: Option<String>,
    pub arch: Option<String>,
    pub state: String,
    /// Extra annotations, e.g. `(Original modules exist)` or `from <kver>`.
    pub note: String,
}

pub fn parse_dkms_line(line: &str) -> Option<DkmsEntry> {
    let (head, tail) = line.trim().rsplit_once(": ")?;
    let (state, note) = tail.split_once(' ').map(|(s, n)| (s, n.trim())).unwrap_or((tail, ""));
    let fields: Vec<&str> = head.split(", ").collect();
    let (module, version, kernel, arch) = match fields.as_slice() {
        [mv] => {
            let (m, v) = mv.split_once('/')?;
            (m, v, None, None)
        }
        [mv, k, a] => {
            let (m, v) = mv.split_once('/')?;
            (m, v, Some(*k), Some(*a))
        }
        [m, v, k, a] => (*m, *v, Some(*k), Some(*a)),
        _ => return None,
    };
    if module.is_empty() || version.is_empty() || state.is_empty() {
        return None;
    }
    Some(DkmsEntry {
        module: module.into(),
        version: version.into(),
        kernel: kernel.map(String::from),
        arch: arch.map(String::from),
        state: state.into(),
        note: note.into(),
    })
}

pub fn parse_dkms_status(text: &str) -> Vec<DkmsEntry> {
    text.lines().filter_map(parse_dkms_line).filter(|e| e.module == PACKAGE).collect()
}

pub fn dkms_present() -> bool {
    crate::util::which("dkms").is_some()
}

/// `dkms status -m winbridge-binfmt` (works without root). Empty if dkms is missing.
pub fn dkms_status() -> Vec<DkmsEntry> {
    match Command::new("dkms").args(["status", "-m", PACKAGE]).output() {
        Ok(o) => parse_dkms_status(&String::from_utf8_lossy(&o.stdout)),
        Err(_) => Vec::new(),
    }
}

// ---------------------------------------------------------------- facts

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Kernel {
    pub pkgbase: String,
    pub version: String,
    pub running: bool,
    /// `/usr/lib/modules/<version>/build` exists, so DKMS can build for it.
    pub headers: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SrcState {
    Missing,
    /// Exactly the embedded sources.
    Same,
    /// Exists with other content or extra files.
    Different,
}

/// The system state the plans are built from.
#[derive(Debug, Clone, Serialize)]
pub struct Facts {
    pub running: String,
    pub kernels: Vec<Kernel>,
    pub dkms: Vec<DkmsEntry>,
    pub src: SrcState,
    pub loaded: bool,
    pub autoload: bool,
}

impl Facts {
    /// DKMS knows this version (any state, including broken).
    fn dkms_known(&self) -> bool {
        self.dkms.iter().any(|e| e.version == VERSION)
    }
    fn installed_for(&self, kver: &str) -> bool {
        self.dkms.iter().any(|e| e.version == VERSION && e.kernel.as_deref() == Some(kver) && e.state == "installed")
    }
}

fn src_state(dir: &Path) -> SrcState {
    let Ok(rd) = std::fs::read_dir(dir) else { return SrcState::Missing };
    let names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let same = names.len() == SOURCES.len()
        && SOURCES.iter().all(|(n, text)| std::fs::read(dir.join(n)).is_ok_and(|b| b == text.as_bytes()));
    if same { SrcState::Same } else { SrcState::Different }
}

pub fn running_kernel() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string()
}

pub fn facts() -> Facts {
    let running = running_kernel();
    let kernels = crate::system::installed_kernels()
        .into_iter()
        .map(|(pkgbase, version)| Kernel {
            headers: Path::new("/usr/lib/modules").join(&version).join("build").is_dir(),
            running: version == running,
            pkgbase,
            version,
        })
        .collect();
    Facts {
        running,
        kernels,
        dkms: dkms_status(),
        src: src_state(Path::new(SRC_DIR)),
        loaded: Path::new(SYS_MODULE).exists(),
        autoload: Path::new(AUTOLOAD).exists(),
    }
}

// ---------------------------------------------------------------- plans

/// Preconditions evaluated when the plan is executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Gate {
    /// A backup of the running kernel exists in BACKUP_ROOT and its checksums verify.
    BackupForRunningKernel,
    /// Lockdown is `[none]` and `sig_enforce` is not `Y` (the module is unsigned).
    UnsignedModulesAllowed,
    DkmsInstalled,
    /// The embedded sources are real module code, not build placeholders.
    RealSources,
    /// `/sys/module/winbridge_binfmt` exists.
    ModuleLoaded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "step", rename_all = "kebab-case")]
pub enum Step {
    Check { gate: Gate },
    Run { argv: Vec<String> },
    Write { path: String, content: String },
    RemoveDir { path: String },
    RemoveFile { path: String },
    /// Informational line (nothing is executed).
    Note { text: String },
}

fn run(argv: &[&str]) -> Step {
    Step::Run { argv: argv.iter().map(|s| s.to_string()).collect() }
}

fn note(text: impl Into<String>) -> Step {
    Step::Note { text: text.into() }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::Check { gate } => f.write_str(match gate {
                Gate::BackupForRunningKernel => "check: a backup of the running kernel exists and verifies (else: sudo winbridge backup)",
                Gate::UnsignedModulesAllowed => "check: lockdown is [none] and sig_enforce is not Y (the module is unsigned)",
                Gate::DkmsInstalled => "check: dkms is installed",
                Gate::RealSources => "check: this winbridge binary embeds the real module sources",
                Gate::ModuleLoaded => "check: /sys/module/winbridge_binfmt exists",
            }),
            Step::Run { argv } => write!(f, "run:   {}", argv.join(" ")),
            Step::Write { path, content } => write!(f, "write: {path} ({} bytes)", content.len()),
            Step::RemoveDir { path } => write!(f, "rm -r: {path}"),
            Step::RemoveFile { path } => write!(f, "rm:    {path}"),
            Step::Note { text } => write!(f, "note:  {text}"),
        }
    }
}

pub fn install_plan(f: &Facts) -> Vec<Step> {
    let mut p = vec![
        Step::Check { gate: Gate::BackupForRunningKernel },
        Step::Check { gate: Gate::UnsignedModulesAllowed },
        Step::Check { gate: Gate::DkmsInstalled },
        Step::Check { gate: Gate::RealSources },
    ];
    let mut known = f.dkms_known();
    match f.src {
        SrcState::Same => p.push(note(format!("{SRC_DIR} already holds these sources"))),
        SrcState::Missing | SrcState::Different => {
            if f.src == SrcState::Different {
                // DKMS's tree links to the source dir, so unregister the version before replacing it.
                if known {
                    p.push(run(&["dkms", "remove", "-m", PACKAGE, "-v", VERSION, "--all"]));
                    known = false;
                }
                p.push(Step::RemoveDir { path: SRC_DIR.into() });
            }
            for (name, text) in SOURCES {
                p.push(Step::Write { path: format!("{SRC_DIR}/{name}"), content: text.into() });
            }
        }
    }
    if known {
        p.push(note(format!("DKMS already has {PACKAGE}/{VERSION}; skipping dkms add")));
    } else {
        p.push(run(&["dkms", "add", "-m", PACKAGE, "-v", VERSION]));
    }
    for k in &f.kernels {
        if !k.headers {
            p.push(note(format!("skipping kernel {} ({}): no headers in /usr/lib/modules/{}/build (install {}-headers)", k.version, k.pkgbase, k.version, k.pkgbase)));
        } else if known && f.installed_for(&k.version) {
            p.push(note(format!("already installed for kernel {}", k.version)));
        } else {
            p.push(run(&["dkms", "install", "-m", PACKAGE, "-v", VERSION, "-k", &k.version]));
        }
    }
    if !f.kernels.iter().any(|k| k.running && k.headers) {
        p.push(note(format!("the running kernel {} has no headers; the module cannot be loaded now", f.running)));
    }
    p.push(Step::Write { path: AUTOLOAD.into(), content: autoload_text() });
    if f.loaded {
        p.push(note(format!("{MODULE} is already loaded")));
    } else {
        p.push(run(&["modprobe", MODULE]));
    }
    p.push(Step::Check { gate: Gate::ModuleLoaded });
    p
}

pub fn remove_plan(f: &Facts) -> Vec<Step> {
    let mut p = Vec::new();
    if f.loaded {
        p.push(run(&["modprobe", "-r", MODULE]));
    }
    if f.dkms_known() {
        p.push(run(&["dkms", "remove", "-m", PACKAGE, "-v", VERSION, "--all"]));
    }
    if f.src != SrcState::Missing {
        p.push(Step::RemoveDir { path: SRC_DIR.into() });
    }
    if f.autoload {
        p.push(Step::RemoveFile { path: AUTOLOAD.into() });
    }
    p
}

// ---------------------------------------------------------------- gates

/// Does the backup directory `name` belong to kernel `release`? Directory names are
/// `<YYYYMMDD>-<release>` or `<YYYYMMDD>-<release>-<n>` (system::backup_create). The
/// `-<n>` suffix is ambiguous (`7.3.6-arch1-2` could be `7.3.6-arch1` plus `-2`), so the
/// backup's own `info/uname.txt` decides when it is readable.
pub fn backup_matches(name: &str, uname_txt: Option<&str>, release: &str) -> bool {
    if release.is_empty() {
        return false;
    }
    if let Some(u) = uname_txt {
        return u.split_whitespace().nth(2) == Some(release);
    }
    let Some(rest) = name.get(9..).filter(|_| name.len() > 9 && name.as_bytes()[..8].iter().all(u8::is_ascii_digit) && name.as_bytes()[8] == b'-') else {
        return false;
    };
    rest == release || rest.strip_prefix(release).and_then(|s| s.strip_prefix('-')).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Backups (newest last) that belong to the running kernel.
pub fn backups_for(release: &str) -> Vec<std::path::PathBuf> {
    crate::system::backups()
        .into_iter()
        .filter(|b| {
            let name = b.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let uname = std::fs::read_to_string(b.join("info/uname.txt")).ok();
            backup_matches(&name, uname.as_deref(), release)
        })
        .collect()
}

fn read_trim(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

/// Active lockdown mode: the bracketed word of `/sys/kernel/security/lockdown`.
pub fn parse_lockdown(text: &str) -> Option<String> {
    let start = text.find('[')? + 1;
    let end = start + text[start..].find(']')?;
    Some(text[start..end].to_string())
}

/// `None` when the lockdown LSM or module signing is absent (then nothing blocks the module).
fn lockdown() -> Option<String> {
    read_trim(LOCKDOWN).and_then(|t| parse_lockdown(&t))
}

fn sig_enforce() -> Option<bool> {
    read_trim(SIG_ENFORCE).map(|s| s == "Y")
}

fn check_gate(gate: Gate, f: &Facts) -> Result<String> {
    match gate {
        Gate::BackupForRunningKernel => {
            let Some(b) = backups_for(&f.running).pop() else {
                return bail(format!(
                    "no backup for the running kernel {} in {}. Create one first: sudo winbridge backup",
                    f.running,
                    crate::system::BACKUP_ROOT
                ));
            };
            eprintln!("verifying {} ...", b.display());
            let (n, bad) = crate::system::verify(&b)?;
            if n == 0 || !bad.is_empty() {
                return bail(format!("backup {} failed verification ({} problems of {n} files). Create a new one: sudo winbridge backup", b.display(), bad.len()));
            }
            Ok(format!("backup {} verified ({n} files)", b.display()))
        }
        Gate::UnsignedModulesAllowed => {
            if let Some(l) = lockdown().filter(|l| l != "none") {
                return bail(format!("kernel lockdown is [{l}]: the kernel refuses unsigned modules, and winbridge_binfmt is not signed with a key the kernel trusts"));
            }
            if sig_enforce() == Some(true) {
                return bail("module signature enforcement is on (sig_enforce=Y): the kernel refuses unsigned modules, and winbridge_binfmt is not signed with a key the kernel trusts");
            }
            Ok("lockdown none, sig_enforce off".into())
        }
        Gate::DkmsInstalled => {
            if !dkms_present() {
                return bail("dkms is not installed (Arch: sudo pacman -S dkms, plus linux-headers / linux-lts-headers)");
            }
            Ok("dkms found".into())
        }
        Gate::RealSources => {
            if let Some((n, _)) = SOURCES.iter().find(|(_, t)| is_placeholder(t)) {
                return bail(format!("this winbridge binary was built without the module sources (kmod/{n} is a placeholder); rebuild it from a complete source tree"));
            }
            Ok("sources embedded".into())
        }
        Gate::ModuleLoaded => {
            if !Path::new(SYS_MODULE).exists() {
                return bail(format!("{SYS_MODULE} does not exist after modprobe; see `journalctl -k`"));
            }
            Ok(format!("{MODULE} loaded"))
        }
    }
}

// ---------------------------------------------------------------- execute

fn exec_step(s: &Step, f: &Facts) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    match s {
        Step::Check { gate } => eprintln!("  ok: {}", check_gate(*gate, f)?),
        Step::Run { argv } => {
            let st = Command::new(&argv[0]).args(&argv[1..]).status().ctx(|| format!("running {}", argv[0]))?;
            if !st.success() {
                return bail(format!("`{}` failed ({st})", argv.join(" ")));
            }
        }
        Step::Write { path, content } => {
            let p = Path::new(path);
            // Only directories created here get a fixed mode; existing ones (/etc/modules-load.d) stay as they are.
            if let Some(dir) = p.parent().filter(|d| !d.exists()) {
                std::fs::create_dir_all(dir).ctx(|| format!("creating {}", dir.display()))?;
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
            }
            crate::util::write_text(p, content)?;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644))?;
        }
        Step::RemoveDir { path } => match std::fs::remove_dir_all(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("removing {path}: {e}").into()),
            _ => {}
        },
        Step::RemoveFile { path } => match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("removing {path}: {e}").into()),
            _ => {}
        },
        Step::Note { .. } => {}
    }
    Ok(())
}

/// Execute a plan as root. Stops at the first failure and reports what was done.
pub fn apply(what: &str, plan: &[Step], f: &Facts, undo: &str) -> Result<()> {
    if !is_root() {
        return bail(format!("{what} needs root: run `sudo winbridge {what}`"));
    }
    let mut done: Vec<String> = Vec::new();
    for s in plan {
        eprintln!("{s}");
        if let Err(e) = exec_step(s, f) {
            return bail(failure_message(&e.to_string(), s, &done, undo));
        }
        if !matches!(s, Step::Check { .. } | Step::Note { .. }) {
            done.push(s.to_string());
        }
    }
    Ok(())
}

/// What `apply` reports when `failed` stops the plan. A failed command or write may already
/// have changed something (`dkms install` half done, a source file written), so "nothing was
/// changed" is only claimed when a check failed before any change.
fn failure_message(err: &str, failed: &Step, done: &[String], undo: &str) -> String {
    let mut msg = format!("{err}\nstopped. ");
    let partial = !matches!(failed, Step::Check { .. } | Step::Note { .. });
    if done.is_empty() && !partial {
        msg.push_str("Nothing was changed.");
    } else {
        msg.push_str("Steps already done:\n");
        for d in done {
            msg.push_str(&format!("  {d}\n"));
        }
        if partial {
            msg.push_str(&format!("  {failed} (failed; may be partly done)\n"));
        }
        msg.push_str(&format!("Undo with: {undo}"));
    }
    msg
}

// ---------------------------------------------------------------- status

/// Taint letters by bit (include/linux/panic.h TAINT_* order; letters as in
/// Documentation/admin-guide/tainted-kernels.rst).
const TAINT_LETTERS: [char; 20] = ['P', 'F', 'S', 'R', 'M', 'B', 'U', 'D', 'A', 'W', 'C', 'I', 'O', 'E', 'L', 'K', 'X', 'T', 'N', 'J'];

pub fn taint_letters(mask: u64) -> Vec<char> {
    TAINT_LETTERS.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, c)| *c).collect()
}

pub fn taint_notes(mask: u64) -> Vec<String> {
    let mut v = Vec::new();
    if mask & (1 << 12) != 0 {
        v.push("O (bit 12): an out-of-tree module is loaded (winbridge_binfmt is one)".to_string());
    }
    if mask & (1 << 13) != 0 {
        v.push("E (bit 13): an unsigned module (or one signed with an untrusted key) is loaded".to_string());
    }
    v
}

#[derive(Debug, Serialize)]
pub struct FallbackRule {
    pub registered: bool,
    pub enabled: bool,
    pub persistent: bool,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub module: &'static str,
    pub version: &'static str,
    pub loaded: bool,
    pub interpreter: Option<String>,
    pub dkms_installed: bool,
    pub dkms: Vec<DkmsEntry>,
    pub sources: String,
    pub sources_state: SrcState,
    pub autoload_file: String,
    pub autoload: bool,
    pub running_kernel: String,
    pub kernels: Vec<KernelStatus>,
    pub tainted: Option<u64>,
    pub taint_flags: String,
    pub taint_notes: Vec<String>,
    pub lockdown: Option<String>,
    pub sig_enforce: Option<bool>,
    pub secure_boot: Option<bool>,
    pub fallback_binfmt: FallbackRule,
}

#[derive(Debug, Serialize)]
pub struct KernelStatus {
    #[serde(flatten)]
    pub kernel: Kernel,
    /// DKMS state for this kernel: installed, built, or none.
    pub dkms: Option<String>,
}

pub fn status() -> Status {
    let f = facts();
    let tainted = read_trim(TAINTED).and_then(|s| s.parse::<u64>().ok());
    let rule = crate::system::binfmt_entries().get(crate::system::BINFMT_NAME).cloned();
    let kernels = f
        .kernels
        .iter()
        .map(|k| KernelStatus {
            dkms: f.dkms.iter().find(|e| e.version == VERSION && e.kernel.as_deref() == Some(&k.version)).map(|e| e.state.clone()),
            kernel: k.clone(),
        })
        .collect();
    Status {
        module: MODULE,
        version: VERSION,
        loaded: f.loaded,
        interpreter: read_trim(INTERPRETER_PARAM),
        dkms_installed: dkms_present(),
        dkms: f.dkms.clone(),
        sources: SRC_DIR.into(),
        sources_state: f.src,
        autoload_file: AUTOLOAD.into(),
        autoload: f.autoload,
        running_kernel: f.running.clone(),
        kernels,
        tainted,
        taint_flags: tainted.map(|t| taint_letters(t).into_iter().collect()).unwrap_or_default(),
        taint_notes: tainted.map(taint_notes).unwrap_or_default(),
        lockdown: lockdown(),
        sig_enforce: sig_enforce(),
        // efivars: 4 attribute bytes, then the value (1 = enabled).
        secure_boot: std::fs::read(SECURE_BOOT).ok().and_then(|b| b.get(4).map(|v| *v == 1)),
        fallback_binfmt: FallbackRule {
            registered: rule.is_some(),
            enabled: rule.is_some_and(|b| b.starts_with("enabled")),
            persistent: Path::new(crate::system::BINFMT_CONF).exists(),
        },
    }
}

/// `doctor` line: (level, detail). Not having the module is fine (binfmt_misc handles MZ).
pub fn doctor_check(f: &Facts) -> (&'static str, String) {
    let installed: Vec<&str> =
        f.dkms.iter().filter(|e| e.version == VERSION && e.state == "installed").filter_map(|e| e.kernel.as_deref()).collect();
    if f.loaded {
        let missing: Vec<&str> = f
            .kernels
            .iter()
            .filter(|k| k.headers && !k.running && !installed.contains(&k.version.as_str()))
            .map(|k| k.version.as_str())
            .collect();
        if !missing.is_empty() {
            return (
                "warn",
                format!("loaded, but DKMS has no build for kernel(s) {} (sudo dkms install -m {PACKAGE} -v {VERSION} -k <kernel>)", missing.join(", ")),
            );
        }
        return ("info", format!("{MODULE} loaded; binfmt_misc rule kept as fallback"));
    }
    if !installed.is_empty() || f.autoload || f.src != SrcState::Missing {
        return ("info", format!("{MODULE} installed but not loaded (sudo modprobe {MODULE}); binfmt_misc handles ./program.exe"));
    }
    ("info", "optional kernel module not installed; binfmt_misc handles ./program.exe (`winbridge kmod install`)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernel(v: &str, running: bool, headers: bool) -> Kernel {
        Kernel { pkgbase: if v.contains("lts") { "linux-lts".into() } else { "linux".into() }, version: v.into(), running, headers }
    }

    fn entry(k: &str, state: &str) -> DkmsEntry {
        DkmsEntry { module: PACKAGE.into(), version: VERSION.into(), kernel: Some(k.into()), arch: Some("x86_64".into()), state: state.into(), note: String::new() }
    }

    fn fresh() -> Facts {
        Facts {
            running: "7.3.6-arch1-2".into(),
            kernels: vec![kernel("6.18.66-1-lts", false, true), kernel("7.3.6-arch1-2", true, true)],
            dkms: vec![],
            src: SrcState::Missing,
            loaded: false,
            autoload: false,
        }
    }

    fn runs(p: &[Step]) -> Vec<String> {
        p.iter().filter_map(|s| if let Step::Run { argv } = s { Some(argv.join(" ")) } else { None }).collect()
    }

    #[test]
    fn install_plan_fresh_system() {
        let p = install_plan(&fresh());
        assert_eq!(&p[..4], &[
            Step::Check { gate: Gate::BackupForRunningKernel },
            Step::Check { gate: Gate::UnsignedModulesAllowed },
            Step::Check { gate: Gate::DkmsInstalled },
            Step::Check { gate: Gate::RealSources },
        ]);
        let writes: Vec<&str> = p.iter().filter_map(|s| if let Step::Write { path, .. } = s { Some(path.as_str()) } else { None }).collect();
        assert_eq!(writes, [
            "/usr/src/winbridge-binfmt-0.10.0/winbridge_binfmt.c",
            "/usr/src/winbridge-binfmt-0.10.0/wb_pe.h",
            "/usr/src/winbridge-binfmt-0.10.0/Makefile",
            "/usr/src/winbridge-binfmt-0.10.0/dkms.conf",
            "/etc/modules-load.d/winbridge.conf",
        ]);
        assert_eq!(runs(&p), [
            "dkms add -m winbridge-binfmt -v 0.10.0",
            "dkms install -m winbridge-binfmt -v 0.10.0 -k 6.18.66-1-lts",
            "dkms install -m winbridge-binfmt -v 0.10.0 -k 7.3.6-arch1-2",
            "modprobe winbridge_binfmt",
        ]);
        assert_eq!(p.last(), Some(&Step::Check { gate: Gate::ModuleLoaded }));
        assert!(autoload_text().lines().any(|l| l == "winbridge_binfmt"));
        assert!(!p.iter().any(|s| matches!(s, Step::RemoveDir { .. })));
    }

    #[test]
    fn install_plan_skips_kernel_without_headers() {
        let mut f = fresh();
        f.kernels[0].headers = false;
        let p = install_plan(&f);
        assert!(!runs(&p).iter().any(|r| r.contains("6.18.66-1-lts")));
        assert!(p.iter().any(|s| matches!(s, Step::Note { text } if text.contains("skipping kernel 6.18.66-1-lts"))));
        f.kernels[1].headers = false;
        assert!(install_plan(&f).iter().any(|s| matches!(s, Step::Note { text } if text.contains("cannot be loaded now"))));
    }

    #[test]
    fn install_plan_replaces_different_sources_after_dkms_remove() {
        let mut f = fresh();
        f.src = SrcState::Different;
        f.dkms = vec![entry("7.3.6-arch1-2", "installed")];
        let p = install_plan(&f);
        let rm = p.iter().position(|s| matches!(s, Step::Run { argv } if argv[1] == "remove")).unwrap();
        let rmdir = p.iter().position(|s| matches!(s, Step::RemoveDir { .. })).unwrap();
        let first_write = p.iter().position(|s| matches!(s, Step::Write { .. })).unwrap();
        assert!(rm < rmdir && rmdir < first_write);
        assert_eq!(runs(&p)[0], "dkms remove -m winbridge-binfmt -v 0.10.0 --all");
        // After the remove the version must be added and installed again on every kernel.
        assert!(runs(&p).contains(&"dkms add -m winbridge-binfmt -v 0.10.0".to_string()));
        assert!(runs(&p).contains(&"dkms install -m winbridge-binfmt -v 0.10.0 -k 7.3.6-arch1-2".to_string()));
        // Different sources unknown to DKMS: no dkms remove (it would fail), just replace.
        f.dkms.clear();
        assert!(!runs(&install_plan(&f)).iter().any(|r| r.contains("remove")));
    }

    #[test]
    fn install_plan_is_idempotent_when_done() {
        let mut f = fresh();
        f.src = SrcState::Same;
        f.dkms = vec![entry("6.18.66-1-lts", "installed"), entry("7.3.6-arch1-2", "installed")];
        f.loaded = true;
        let p = install_plan(&f);
        assert!(runs(&p).is_empty(), "{:?}", runs(&p));
        assert!(!p.iter().any(|s| matches!(s, Step::Write { path, .. } if path.starts_with("/usr/src"))));
    }

    #[test]
    fn remove_plan_contents() {
        let mut f = fresh();
        assert!(remove_plan(&f).is_empty());
        f.loaded = true;
        f.dkms = vec![entry("7.3.6-arch1-2", "installed")];
        f.src = SrcState::Same;
        f.autoload = true;
        assert_eq!(remove_plan(&f), vec![
            run(&["modprobe", "-r", "winbridge_binfmt"]),
            run(&["dkms", "remove", "-m", "winbridge-binfmt", "-v", "0.10.0", "--all"]),
            Step::RemoveDir { path: "/usr/src/winbridge-binfmt-0.10.0".into() },
            Step::RemoveFile { path: "/etc/modules-load.d/winbridge.conf".into() },
        ]);
    }

    #[test]
    fn backup_for_running_kernel() {
        let r = "7.3.6-arch1-2";
        assert!(backup_matches("20261204-7.3.6-arch1-2", None, r));
        assert!(backup_matches("20261204-7.3.6-arch1-2-3", None, r));
        // A backup of another kernel does not count.
        assert!(!backup_matches("20261128-7.3.6-arch1-1", None, r));
        assert!(!backup_matches("20261128-6.18.66-1-lts", None, r));
        assert!(!backup_matches("20261204-7.3.6-arch1-22", None, r));
        assert!(!backup_matches("garbage", None, r));
        assert!(!backup_matches("20261204-", None, ""));
        // The name alone is ambiguous; uname.txt in the backup decides.
        let uname = "Linux host 7.3.6-arch1 #1 SMP PREEMPT_DYNAMIC x86_64 GNU/Linux\n";
        assert!(backup_matches("20261204-7.3.6-arch1-2", Some(uname), "7.3.6-arch1"));
        assert!(!backup_matches("20261204-7.3.6-arch1-2", Some(uname), r));
    }

    #[test]
    fn dkms_status_lines() {
        // Formats from do_status / do_status_weak in /usr/bin/dkms (dkms 3.4.5).
        let text = "winbridge-binfmt/0.10.0, 7.3.6-arch1-2, x86_64: installed\n\
                    winbridge-binfmt/0.10.0, 6.18.66-1-lts, x86_64: built (Original modules exist)\n\
                    winbridge-binfmt/0.6.9: added\n\
                    winbridge-binfmt/0.6.8: broken\n\
                    winbridge-binfmt, 0.10.0, 7.4.0-arch1-1, x86_64: installed-weak from 7.3.6-arch1-2\n\
                    nvidia/580.1, 7.3.6-arch1-2, x86_64: installed\n\
                    Error! nonsense\n";
        let e = parse_dkms_status(text);
        assert_eq!(e.len(), 5);
        assert_eq!(e[0], entry("7.3.6-arch1-2", "installed"));
        assert_eq!((e[1].state.as_str(), e[1].note.as_str()), ("built", "(Original modules exist)"));
        assert_eq!((e[2].version.as_str(), e[2].kernel.as_deref(), e[2].state.as_str()), ("0.6.9", None, "added"));
        assert_eq!(e[3].state, "broken");
        assert_eq!((e[4].state.as_str(), e[4].note.as_str(), e[4].kernel.as_deref()), ("installed-weak", "from 7.3.6-arch1-2", Some("7.4.0-arch1-1")));
        assert!(parse_dkms_status("").is_empty());
    }

    #[test]
    fn lockdown_and_taint() {
        assert_eq!(parse_lockdown("[none] integrity confidentiality").as_deref(), Some("none"));
        assert_eq!(parse_lockdown("none [integrity] confidentiality").as_deref(), Some("integrity"));
        assert_eq!(taint_letters((1 << 12) | (1 << 13)), ['O', 'E']);
        assert_eq!(taint_notes(4096 | 8192).len(), 2);
        assert!(taint_letters(0).is_empty());
    }

    #[test]
    fn doctor_levels() {
        let mut f = fresh();
        assert!(doctor_check(&f).1.contains("not installed"));
        f.autoload = true;
        assert!(doctor_check(&f).1.contains("not loaded"));
        f.loaded = true;
        f.dkms = vec![entry("7.3.6-arch1-2", "installed")];
        assert_eq!(doctor_check(&f).0, "warn");
        f.dkms.push(entry("6.18.66-1-lts", "installed"));
        assert_eq!(doctor_check(&f).0, "info");
    }

    #[test]
    fn failure_message_never_claims_nothing_changed_after_a_failed_command() {
        let gate = Step::Check { gate: Gate::DkmsInstalled };
        assert!(failure_message("e", &gate, &[], "undo").ends_with("Nothing was changed."));
        let add = run(&["dkms", "add", "-m", PACKAGE, "-v", VERSION]);
        let m = failure_message("e", &add, &[], "sudo winbridge kmod remove --apply");
        assert!(!m.contains("Nothing was changed"), "{m}");
        assert!(m.contains("dkms add") && m.contains("may be partly done") && m.contains("Undo with"));
    }

    #[test]
    fn embedded_sources() {
        if SOURCES.iter().all(|(_, t)| is_placeholder(t)) {
            eprintln!("kmod/ holds placeholders; skipping source checks");
            return;
        }
        for (n, t) in SOURCES {
            assert!(!is_placeholder(t), "kmod/{n} is empty or a placeholder");
        }
        assert_eq!(SRC_DIR, format!("/usr/src/{PACKAGE}-{VERSION}"));
        let conf = SOURCES[3].1;
        assert!(conf.contains(&format!("PACKAGE_NAME=\"{PACKAGE}\"")));
        assert!(conf.contains(&format!("PACKAGE_VERSION=\"{VERSION}\"")));
        assert!(conf.contains(&format!("BUILT_MODULE_NAME[0]=\"{MODULE}\"")));
        assert!(SOURCES[0].1.contains("interpreter"));
    }
}
