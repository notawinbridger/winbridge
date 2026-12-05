//! Running programs: environment assembly, supervision, logging, history,
//! installers and desktop entries.

use crate::analyze::{self, FileKind};
use crate::config::{self, App, AppDb, AppKind, Config, Settings};
use crate::paths::{home, Paths};
use crate::prefix;
use crate::runtime::{self, Kind, Runtime, Selection};
use crate::util::{bail, file_time, now, read_json, Ctx, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use winbridge_pe::{PeInfo, Subsystem};

/// One finished (or failed) launch, appended to `history.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Session {
    pub app: String,
    pub exe: PathBuf,
    pub runtime: String,
    pub started: u64,
    pub ended: u64,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub log: PathBuf,
    pub error: Option<String>,
    /// Ended by `winbridge stop`.
    #[serde(default)]
    pub stopped: bool,
}

pub fn history(paths: &Paths) -> Vec<Session> {
    std::fs::read_to_string(paths.history_file())
        .map(|s| s.lines().filter_map(|l| serde_json::from_str(l).ok()).collect())
        .unwrap_or_default()
}

fn append_history(paths: &Paths, s: &Session) -> Result<()> {
    std::fs::create_dir_all(&paths.state)?;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(paths.history_file())?;
    writeln!(f, "{}", serde_json::to_string(s)?)?;
    Ok(())
}

pub fn refuse_root() -> Result<()> {
    if crate::util::is_root() {
        return bail("refusing to run Windows programs as root. Run winbridge as your normal user");
    }
    Ok(())
}

/// Absolute path without requiring the file to stay put (symlinks resolved).
pub fn absolute(p: &Path) -> Result<PathBuf> {
    p.canonicalize().ctx(|| format!("{}", p.display()))
}

/// Why `path` cannot be started as a program, or `None` if it can (PE executable or .msi).
pub fn refusal(path: &Path, kind: &FileKind) -> Option<String> {
    let p = path.display();
    match kind {
        FileKind::Pe(pe) if !pe.subsystem.is_user_mode() => Some(format!(
            "{p} is a {} image ({}), not a Windows application; it cannot run in user space",
            pe.subsystem.as_str(),
            if pe.is_dll { "DLL" } else { "executable" }
        )),
        FileKind::Pe(pe) if pe.is_dll => Some(format!(
            "{p} is a Windows DLL (library), not a program; it is loaded by the program that needs it. Inspect it with: winbridge inspect {p}"
        )),
        FileKind::Pe(_) | FileKind::Msi => None,
        FileKind::Dos => Some(format!(
            "{p} starts with MZ but has no PE header: a 16-bit DOS program (or a damaged file). Wine cannot run it; use DOSBox"
        )),
        FileKind::Other => Some(format!("{p} is not a Windows program")),
    }
}

/// What the `winbridge-exec` entry point (binfmt_misc or the kernel module) does with a file.
#[derive(Debug, PartialEq, Eq)]
pub enum ExecAction {
    Run,
    /// `.msi` packages are always installers.
    Install,
    /// Exit code 126 ("cannot execute") with this message.
    Refuse(String),
}

pub fn exec_action(path: &Path, kind: &FileKind) -> ExecAction {
    match (kind, refusal(path, kind)) {
        (_, Some(m)) => ExecAction::Refuse(m),
        (FileKind::Msi, None) => ExecAction::Install,
        _ => ExecAction::Run,
    }
}

fn pe_of(path: &Path) -> Result<(FileKind, Option<PeInfo>)> {
    let kind = analyze::classify(path)?;
    if let Some(m) = refusal(path, &kind) {
        return bail(m);
    }
    let pe = match &kind {
        FileKind::Pe(pe) => Some((**pe).clone()),
        _ => None,
    };
    Ok((kind, pe))
}

/// The runtime `launch` picks for the app's own program.
pub fn runtime_for(paths: &Paths, cfg: &Config, app: &App) -> Result<Runtime> {
    let (kind, pe) = pe_of(&app.exe)?;
    let (settings, _) = effective_settings(paths, app)?;
    let probe = pe.unwrap_or_else(installer_probe);
    let is_installer = app.kind == AppKind::Installer || analyze::looks_like_installer(&app.exe, &kind);
    Ok(runtime::select(&runtime::discover(paths), settings.runtime.as_deref(), cfg, &probe, is_installer)?.runtime)
}

/// Settings after applying matching profiles and then the app's own settings.
fn effective_settings(paths: &Paths, app: &App) -> Result<(Settings, Vec<String>)> {
    let sha = crate::util::sha256_file(&app.exe).unwrap_or_default();
    let mut s = Settings::default();
    let mut used = Vec::new();
    for (file, prof) in config::load_profiles(paths)? {
        if prof.matches(&app.exe, &sha) {
            s = config::merge(&s, &prof.settings);
            used.push(if prof.name.is_empty() { file.display().to_string() } else { prof.name.clone() });
        }
    }
    Ok((config::merge(&s, &app.settings), used))
}

#[derive(Default)]
pub struct Options {
    pub args: Vec<String>,
    pub wait_all: Option<bool>,
    pub verbose: bool,
    /// Installers: list the prefix's programs once the prefix exists, before the program starts.
    pub snapshot: Option<std::cell::RefCell<BTreeSet<PathBuf>>>,
}

/// Log file opened for one session, shared by the output-copy threads.
struct Log {
    file: Arc<Mutex<File>>,
    path: PathBuf,
}

impl Log {
    fn open(paths: &Paths, app_id: &str, started: u64) -> Result<Log> {
        let dir = paths.logs().join(app_id);
        std::fs::create_dir_all(&dir).ctx(|| format!("creating {}", dir.display()))?;
        let path = dir.join(format!("{}.log", file_time(started)));
        // Append: a second run started in the same second must not truncate the first one's log.
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ctx(|| format!("creating {}", path.display()))?;
        Ok(Log { file: Arc::new(Mutex::new(file)), path })
    }
    fn line(&self, s: &str) {
        if let Ok(mut f) = self.file.lock() {
            let _ = writeln!(f, "[winbridge] {s}");
        }
    }
    /// Copy a child's pipe into the log, optionally echoing it to our stderr.
    fn pump(&self, mut src: impl Read + Send + 'static, echo: bool) -> std::thread::JoinHandle<()> {
        let file = self.file.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = src.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if let Ok(mut f) = file.lock() {
                    let _ = f.write_all(&buf[..n]);
                }
                if echo {
                    let _ = std::io::stderr().write_all(&buf[..n]);
                }
            }
        })
    }
}

/// Start a program in an app's prefix and supervise it until it (and, by default, the prefix) exits.
/// `program` is the file to start; for ordinary runs it is `app.exe`.
pub fn launch(paths: &Paths, cfg: &Config, app: &App, program: &Path, opts: &Options) -> Result<i32> {
    refuse_root()?;
    let (kind, pe) = pe_of(program)?;
    // A hidden entry gives the shell's dock and task list this program's name and icon (StartupWMClass).
    if app.kind == AppKind::Application && !desktop_file(&app.id).exists() {
        let _ = write_desktop_entry(paths, app, Some(false));
    }
    let (settings, profiles) = effective_settings(paths, app)?;
    config::validate_settings(&settings)?;
    let runtimes = runtime::discover(paths);
    let probe = match &pe {
        Some(pe) => pe.clone(),
        None => installer_probe(),
    };
    let is_installer = app.kind == AppKind::Installer || analyze::looks_like_installer(program, &kind);
    let Selection { runtime: rt, reason } = runtime::select(&runtimes, settings.runtime.as_deref(), cfg, &probe, is_installer)?;

    let started = now();
    let log = Log::open(paths, &app.id, started)?;
    log.line(&format!("app {} ({})", app.name, app.id));
    log.line(&format!("program {}", program.display()));
    log.line(&format!("runtime {} {} [{}]: {reason}", rt.id, rt.version, rt.root.display()));
    if !profiles.is_empty() {
        log.line(&format!("profiles {}", profiles.join(", ")));
    }
    let mut session = Session {
        app: app.id.clone(),
        exe: program.to_path_buf(),
        runtime: rt.id.clone(),
        started,
        log: log.path.clone(),
        ..Default::default()
    };
    let result = supervise(paths, cfg, app, program, &kind, pe.as_ref(), &settings, &rt, &log, opts);
    session.ended = now();
    session.stopped = std::fs::remove_file(paths.state.join("running").join(format!("{}.stopped", app.id))).is_ok();
    if session.stopped {
        log.line("stopped by user (winbridge stop)");
    }
    match &result {
        Ok((code, sig)) => {
            session.exit_code = *code;
            session.signal = *sig;
            log.line(&format!("exited code={code:?} signal={sig:?} after {}s", session.ended.saturating_sub(started)));
        }
        Err(e) => {
            session.error = Some(e.to_string());
            log.line(&format!("error: {e}"));
        }
    }
    append_history(paths, &session)?;
    AppDb::update(paths, |db| {
        if let Some(a) = db.get_mut(&app.id) {
            a.last_run = Some(started);
        }
        Ok(())
    })?;
    let (code, sig) = result.map_err(|e| format!("{e} (log: {})", log.path.display()))?;
    Ok(code.unwrap_or(128 + sig.unwrap_or(0)))
}

/// Stand-in PE description for MSI packages (msiexec is an x86-64 built-in on 64-bit prefixes).
fn installer_probe() -> PeInfo {
    let mut f = vec![0u8; 0x400];
    f[0..2].copy_from_slice(b"MZ");
    f[0x3c] = 0x80;
    f[0x80..0x84].copy_from_slice(b"PE\0\0");
    f[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    f[0x94..0x96].copy_from_slice(&240u16.to_le_bytes());
    f[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    f[0x98 + 60..0x98 + 64].copy_from_slice(&0x200u32.to_le_bytes());
    f[0x98 + 68] = 2;
    winbridge_pe::parse(&f[..]).expect("static probe image is valid")
}

/// A run in progress: `<state>/running/<app>.json`, removed when the run ends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Running {
    pub pid: u32,
    pub confined: bool,
    pub runtime: String,
    pub wineprefix: PathBuf,
    pub started: u64,
    /// Process start time (clock ticks since boot, /proc/<pid>/stat field 22), guards against PID reuse.
    pub start_ticks: u64,
}

struct RunFile(PathBuf, u32);

impl RunFile {
    fn create(paths: &Paths, app_id: &str, r: Running) -> Option<RunFile> {
        let p = paths.state.join("running").join(format!("{app_id}.json"));
        let pid = r.pid;
        crate::util::write_json(&p, &r).ok().map(|_| RunFile(p, pid))
    }
}

impl Drop for RunFile {
    fn drop(&mut self) {
        // A later run of the same app may have replaced the file; leave its record alone.
        let ours = std::fs::read(&self.0).ok().and_then(|b| serde_json::from_slice::<Running>(&b).ok()).is_some_and(|r| r.pid == self.1);
        if ours {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// A live run in this app's prefix that a new run would collide with. A confined run has a
/// private wineserver, so any second run in the same prefix would start another server and
/// both would write the registry files at once.
fn prefix_conflict(paths: &Paths, app: &App, confined: bool) -> Result<Option<String>> {
    let db = AppDb::load(paths)?;
    let ids: Vec<String> = std::iter::once(app.id.clone()).chain(db.sharing_prefix(app).map(|a| a.id.clone())).collect();
    Ok(ids.into_iter().find(|id| running(paths, id).is_some_and(|r| confined || r.confined)))
}

/// Lock on the prefix for the whole run: shared for unconfined runs, exclusive for sandboxed
/// ones, so two launches started together cannot both pass `prefix_conflict` before either
/// writes its run record. The kernel drops it when the process ends. None = held elsewhere.
pub fn lock_prefix(app: &App, confined: bool) -> Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(&app.prefix).ctx(|| format!("creating {}", app.prefix.display()))?;
    let path = app.prefix.join(".winbridge-lock");
    // O_NOFOLLOW: the prefix folder is writable from inside the sandbox.
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .ctx(|| format!("opening {}", path.display()))?;
    let r = if confined { f.try_lock() } else { f.try_lock_shared() };
    match r {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("locking {}: {e}", path.display()).into()),
    }
}

/// Signals that end a supervised run: SIGTERM/SIGHUP always; SIGINT only for
/// confined runs (unconfined programs share our terminal's process group and
/// already receive the Ctrl-C themselves).
fn term_signals() -> libc::sigset_t {
    // SAFETY: plain sigset manipulation on a local value.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        set
    }
}

/// The run in progress in this process (paths, app ID, confined); `None` between runs.
static CURRENT_RUN: Mutex<Option<(Paths, String, bool)>> = Mutex::new(None);

fn set_current_run(run: Option<(Paths, String, bool)>) {
    *CURRENT_RUN.lock().unwrap_or_else(|e| e.into_inner()) = run;
}

/// Block the termination signals in this process and handle them on a thread
/// with `sigwait` (no async-signal-safety constraints). While a run lasts a
/// signal stops the program; between runs, the signal exits WinBridge as usual.
fn forward_signals(paths: &Paths, app_id: &str, confined: bool) {
    set_current_run(Some((paths.clone(), app_id.to_string(), confined)));
    let set = term_signals();
    // SAFETY: changes only this thread's mask; threads spawned later inherit it.
    unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) };
    // One waiter per process: with several runs in one process (`redist install app a b`),
    // a waiter left over from an earlier run would take signals meant for the current one.
    static WAITER: std::sync::Once = std::sync::Once::new();
    WAITER.call_once(|| {
        std::thread::spawn(move || loop {
            let mut sig: libc::c_int = 0;
            // SAFETY: set is a valid, initialised sigset; sig is a valid out pointer.
            if unsafe { libc::sigwait(&set, &mut sig) } != 0 {
                return;
            }
            let run = CURRENT_RUN.lock().unwrap_or_else(|e| e.into_inner()).clone();
            match run {
                None => std::process::exit(128 + sig),
                Some((_, _, false)) if sig == libc::SIGINT => continue,
                Some((paths, app_id, _)) => {
                    // No run record to act on (not started yet, or it could not be written):
                    // do what the signal would have done unblocked instead of ignoring it.
                    if !matches!(stop(&paths, &app_id), Ok(true)) {
                        std::process::exit(128 + sig);
                    }
                }
            }
        });
    });
}

/// Start time of a process in clock ticks since boot (field 22 of /proc/<pid>/stat).
/// Wine rewrites its command line to the Windows path, so the cmdline cannot identify it.
pub fn proc_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name (field 2) may contain spaces or ')'; fields resume after the last ')'.
    let rest = &stat[stat.rfind(')')? + 2..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

fn pid_alive(pid: u32, start_ticks: u64) -> bool {
    proc_start(pid) == Some(start_ticks)
}

/// The live run of an app, if any (stale files from crashes are cleaned up).
pub fn running(paths: &Paths, app_id: &str) -> Option<Running> {
    let p = paths.state.join("running").join(format!("{app_id}.json"));
    let r: Running = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
    if pid_alive(r.pid, r.start_ticks) {
        Some(r)
    } else {
        let _ = std::fs::remove_file(&p);
        None
    }
}

/// Processes using a Wine prefix (its `WINEPREFIX` in their environment) and their summed
/// proportional memory (PSS, KiB): shared libraries count once across them, not once per process.
/// Only this user's processes are readable; that is every process WinBridge started.
pub fn prefix_usage(wineprefix: &Path) -> (usize, u64) {
    let want = wineprefix.as_os_str().as_encoded_bytes();
    let want = want.strip_suffix(b"/").unwrap_or(want);
    let (mut procs, mut pss) = (0, 0);
    let Ok(rd) = std::fs::read_dir("/proc") else { return (0, 0) };
    for e in rd.flatten() {
        let name = e.file_name();
        if !name.as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        let Ok(env) = std::fs::read(e.path().join("environ")) else { continue };
        // Proton writes the prefix with a trailing slash.
        let uses = env.split(|b| *b == 0).filter_map(|v| v.strip_prefix(b"WINEPREFIX=")).any(|v| v.strip_suffix(b"/").unwrap_or(v) == want);
        if !uses {
            continue;
        }
        procs += 1;
        let rollup = std::fs::read_to_string(e.path().join("smaps_rollup")).unwrap_or_default();
        pss += rollup.lines().find_map(|l| l.strip_prefix("Pss:")).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).unwrap_or(0);
    }
    (procs, pss)
}

/// Stop a running app: kill its sandbox, or every process in its prefix.
pub fn stop(paths: &Paths, app_id: &str) -> Result<bool> {
    let Some(r) = running(paths, app_id) else { return Ok(false) };
    // Tell the supervising process this exit was requested, for the log and history.
    let marker = paths.state.join("running").join(format!("{app_id}.stopped"));
    let _ = std::fs::write(&marker, b"");
    let result = (|| {
        if r.confined {
            // Killing bwrap kills its PID namespace (--die-with-parent).
            let st = Command::new("kill").args(["-TERM", &r.pid.to_string()]).status()?;
            if !st.success() {
                return bail(format!("could not signal process {}", r.pid));
            }
        } else {
            let rt = runtime::discover(paths).into_iter().find(|x| x.id == r.runtime).ok_or_else(|| format!("runtime {} not found", r.runtime))?;
            prefix::kill_server(&rt, &r.wineprefix);
        }
        Ok(true)
    })();
    // A failed stop must not make the run's eventual exit look user-requested.
    if result.is_err() {
        let _ = std::fs::remove_file(&marker);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn supervise(
    paths: &Paths,
    cfg: &Config,
    app: &App,
    program: &Path,
    kind: &FileKind,
    pe: Option<&PeInfo>,
    settings: &Settings,
    rt: &Runtime,
    log: &Log,
    opts: &Options,
) -> Result<(Option<i32>, Option<i32>)> {
    let wineprefix = app.wineprefix();
    // Before ensure/prepare: a refused run must not touch a prefix another run is using.
    let isolation = settings.isolation.clone().unwrap_or_else(|| cfg.isolation.clone());
    let confined = isolation == "bwrap";
    let _prefix_lock = lock_prefix(app, confined)?;
    let other = prefix_conflict(paths, app, confined)?;
    if _prefix_lock.is_none() || other.is_some() {
        let other = other.unwrap_or_else(|| "another WinBridge run".into());
        return bail(format!(
            "{other} is running in this prefix, and a sandboxed run keeps its own Wine server: a second server on the same prefix would corrupt it. Wait for it to end or `winbridge stop {other}`"
        ));
    }
    prefix::check_links(&wineprefix)?;
    // `ensure` would run wineboot on the host in a folder a sandboxed program may have filled (it can
    // delete system.reg): Wine would load its planted DLLs outside the sandbox.
    if confined && wineprefix.exists() && !prefix::exists(&wineprefix) {
        return bail(format!(
            "{} is incomplete (no system.reg); a sandboxed run does not repair it. delete the folder to start again",
            wineprefix.display()
        ));
    }
    {
        let mut f = log.file.lock().map_err(|_| "log lock poisoned")?;
        let template = paths.data.join("templates").join(&rt.id).join("pfx");
        let created = prefix::ensure(rt, &wineprefix, Some(&template), &cfg.wine_debug, &mut *f)?;
        // Host-side Wine in a prefix a sandboxed program wrote to would run its planted DLLs and
        // registry entries outside the sandbox: theme a sandboxed prefix only while it is new.
        // A failed theme must not stop the program from starting.
        if !confined || created {
            if let Err(e) = prefix::apply_theme(rt, &wineprefix, &cfg.theme, &cfg.wine_debug, confined, &paths.cache, &mut *f) {
                let _ = writeln!(f, "theme not applied: {e}");
            }
        }
    }
    if let Some(snap) = &opts.snapshot {
        *snap.borrow_mut() = program_files(&wineprefix.join("drive_c"));
    }
    let sandbox = settings.sandbox.unwrap_or(cfg.sandbox);
    let win_path = prefix::prepare(&wineprefix, program, sandbox)?;
    log.line(&format!("sandbox {sandbox}; windows path {win_path}"));

    let mut overrides = settings.dll_overrides.clone();
    // WinBridge owns desktop integration; stop Wine creating its own menu entries and file associations.
    overrides.entry("winemenubuilder.exe".into()).or_default();
    let mut env = prefix::base_env(rt, &wineprefix, &cfg.wine_debug);
    env.push(("WINEDLLOVERRIDES".into(), config::dll_override_string(&overrides)));
    env.extend(settings.env.iter().map(|(k, v)| (k.clone(), v.clone())));

    let mut argv: Vec<String> = match kind {
        FileKind::Msi => vec!["msiexec".into(), "/i".into(), win_path],
        _ => vec![win_path],
    };
    argv.extend(settings.args.iter().cloned());
    argv.extend(opts.args.iter().cloned());

    let (exe, argv) = match (&rt.kind, &rt.proton) {
        (Kind::Proton, Some(p)) => (p.clone(), std::iter::once("run".to_string()).chain(argv).collect::<Vec<_>>()),
        _ => (rt.wine.clone(), argv),
    };
    let cwd = program.parent().unwrap_or(Path::new("/"));
    let wait_all = opts.wait_all.unwrap_or(cfg.wait_for_prefix);
    let mut cmd = if confined {
        let network = settings.network.unwrap_or(cfg.network);
        let spec = crate::sandbox::Spec {
            runtime: rt,
            prefix_dir: &app.prefix,
            program_dir: (!program.starts_with(&app.prefix)).then_some(cwd),
            network,
            controllers: settings.controllers.unwrap_or(false),
            cwd,
        };
        log.line(&format!("isolation bwrap; network {network}; controllers {}", spec.controllers));
        crate::sandbox::command(&spec, &exe, &argv, wait_all)?
    } else {
        let mut c = Command::new(&exe);
        c.args(&argv);
        c
    };
    cmd.envs(env.iter().cloned()).current_dir(cwd);
    for (k, v) in &env {
        if k != "WINEPREFIX" {
            log.line(&format!("env {k}={v}"));
        }
    }
    log.line(&format!("exec {} {}", cmd.get_program().to_string_lossy(), argv.join(" ")));

    let console = pe.is_some_and(|p| p.subsystem == Subsystem::WindowsConsole);
    let interactive = console && std::io::stdin().is_terminal();
    // Console programs keep the terminal; GUI programs' output only goes to the log.
    cmd.stdin(if interactive { Stdio::inherit() } else { Stdio::null() });
    cmd.stdout(if console { Stdio::inherit() } else { Stdio::piped() });
    cmd.stderr(Stdio::piped());
    forward_signals(paths, &app.id, confined);
    // Marks the run as over however supervise() returns (success or error).
    struct RunOver;
    impl Drop for RunOver {
        fn drop(&mut self) {
            set_current_run(None);
        }
    }
    let _over = RunOver;
    // The child must not inherit our blocked mask.
    // SAFETY: sigemptyset/sigprocmask are async-signal-safe, as pre_exec requires.
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            let mut empty: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut empty);
            libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
            Ok(())
        });
    }
    let mut child = cmd.spawn().ctx(|| format!("starting {}", cmd.get_program().to_string_lossy()))?;
    // Confined: bwrap, which lives until the in-sandbox wait ends and is what `stop` kills.
    // Unconfined: this process, so the run stays visible (and stoppable) during `wineserver -w`
    // after the started program itself has exited.
    let pid = if confined { child.id() } else { std::process::id() };
    let _running = RunFile::create(paths, &app.id, Running {
        pid,
        confined,
        runtime: rt.id.clone(),
        wineprefix: wineprefix.clone(),
        started: now(),
        start_ticks: proc_start(pid).unwrap_or(0),
    });
    let mut pumps = Vec::new();
    if let Some(out) = child.stdout.take() {
        pumps.push(log.pump(out, opts.verbose));
    }
    if let Some(err) = child.stderr.take() {
        pumps.push(log.pump(err, opts.verbose || console));
    }
    let status = child.wait()?;
    // Confined runs already waited inside the sandbox (its wineserver is private).
    if wait_all && !confined {
        log.line("waiting for remaining processes in the prefix (wineserver -w)");
        prefix::wait_server(rt, &wineprefix, &cfg.wine_debug);
    }
    // With --no-wait, prefix processes (services.exe, explorer.exe, the program's children)
    // still hold the pipes; joining would wait for them after all.
    if wait_all || confined {
        for p in pumps {
            let _ = p.join();
        }
    }
    use std::os::unix::process::ExitStatusExt;
    Ok((status.code(), status.signal()))
}

/// Get or create the app entry for a program that is run directly.
pub fn app_for(paths: &Paths, exe: &Path, kind: AppKind) -> Result<App> {
    let exe = absolute(exe)?;
    if let Some(a) = AppDb::load(paths)?.by_exe(&exe) {
        return Ok(a.clone());
    }
    let (_, pe) = pe_of(&exe)?;
    let id = config::app_id(&exe);
    let app = App {
        prefix: paths.prefixes().join(&id),
        id,
        name: exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        exe: exe.clone(),
        kind,
        arch: pe.map(|p| p.arch.as_str().to_string()).unwrap_or_else(|| "msi".into()),
        settings: Settings::default(),
        installed_from: None,
        created: now(),
        last_run: None,
    };
    AppDb::update(paths, |db| match db.by_exe(&exe) {
        // Another process registered it meanwhile.
        Some(a) => Ok(a.clone()),
        None => {
            db.upsert(app.clone());
            Ok(app)
        }
    })
}

/// Windows programs under `drive_c`, excluding Wine's own `windows/` tree.
fn program_files(drive_c: &Path) -> BTreeSet<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut BTreeSet<PathBuf>) {
        if depth > 8 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() {
                walk(&p, depth + 1, out);
            } else if ft.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) {
                out.insert(p);
            }
        }
    }
    let mut out = BTreeSet::new();
    let Ok(rd) = std::fs::read_dir(drive_c) else { return out };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if name != "windows" && e.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&e.path(), 0, &mut out);
        }
    }
    out
}

const NOT_MAIN: [&str; 12] =
    ["unins", "uninst", "setup", "install", "update", "crash", "helper", "redist", "dxsetup", "vc_redist", "report", "elevate"];

/// Rank new executables: real GUI programs first, then by size.
pub fn rank_candidates(new: &[PathBuf]) -> Vec<PathBuf> {
    let mut scored: Vec<(i64, PathBuf)> = new
        .iter()
        .filter(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            !NOT_MAIN.iter().any(|bad| n.contains(bad))
        })
        .map(|p| {
            let size = std::fs::metadata(p).map(|m| m.len() as i64).unwrap_or(0);
            let gui = std::fs::File::open(p)
                .ok()
                .and_then(|f| winbridge_pe::parse(&f).ok())
                .is_some_and(|pe| pe.subsystem == Subsystem::WindowsGui && !pe.is_dll);
            (if gui { 1 << 40 } else { 0 } + size, p.clone())
        })
        .collect();
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    scored.into_iter().map(|(_, p)| p).collect()
}

/// Run an installer in a fresh prefix and register the program it installed.
pub fn install(paths: &Paths, cfg: &Config, installer: &Path, name: Option<&str>, opts: &Options) -> Result<App> {
    refuse_root()?;
    let installer = absolute(installer)?;
    let id = config::app_id(&installer);
    let db = AppDb::load(paths)?;
    if let Some(existing) = db.get(&id) {
        if existing.kind == AppKind::Application {
            return bail(format!("already installed as '{}' ({}). Remove it first with `winbridge remove {}`", existing.name, existing.id, existing.id));
        }
    }
    let mut app = app_for(paths, &installer, AppKind::Installer)?;
    let drive_c = app.wineprefix().join("drive_c");
    let run_opts = Options {
        args: opts.args.clone(),
        verbose: opts.verbose,
        wait_all: Some(true),
        snapshot: Some(Default::default()),
    };
    let code = launch(paths, cfg, &app, &installer, &run_opts)?;
    let before = run_opts.snapshot.map(|s| s.into_inner()).unwrap_or_default();
    let after = program_files(&drive_c);
    let new: Vec<PathBuf> = after.difference(&before).cloned().collect();
    let ranked = rank_candidates(&new);
    eprintln!("installer exited with code {code}; {} new program(s) in the prefix", new.len());

    let chosen = match ranked.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        many if std::io::stdin().is_terminal() => {
            for (i, p) in many.iter().enumerate().take(20) {
                eprintln!("  [{}] {}", i + 1, p.strip_prefix(&drive_c).unwrap_or(p).display());
            }
            eprint!("Which program should this app start? [1] ");
            let _ = std::io::stderr().flush();
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            let i: usize = line.trim().parse().unwrap_or(1);
            Some(many.get(i.saturating_sub(1)).unwrap_or(&many[0]).clone())
        }
        many => Some(many[0].clone()),
    };
    let found = chosen.is_some();
    app = AppDb::update(paths, |db| {
        let slot = db.get_mut(&app.id).ok_or("app entry vanished during install")?;
        if let Some(exe) = chosen {
            slot.exe = exe.clone();
            slot.kind = AppKind::Application;
            slot.installed_from = Some(installer.clone());
            if let Some(n) = name {
                slot.name = n.to_string();
            } else if let Some(stem) = exe.file_stem() {
                slot.name = stem.to_string_lossy().into_owned();
            }
            if let Ok(f) = std::fs::File::open(&exe) {
                if let Ok(pe) = winbridge_pe::parse(&f) {
                    slot.arch = pe.arch.as_str().to_string();
                }
            }
        }
        Ok(slot.clone())
    })?;
    if found {
        write_desktop_entry(paths, &app, Some(true))?;
    } else {
        eprintln!(
                "no new program found. The prefix is kept at {}.\nPick one later with `winbridge configure {} --exe <path>`, or delete it with `winbridge remove {}`",
                app.wineprefix().display(),
                app.id,
                app.id
            );
    }
    Ok(app)
}

pub fn desktop_dir() -> PathBuf {
    match std::env::var_os("XDG_DATA_HOME") {
        Some(d) if Path::new(&d).is_absolute() => PathBuf::from(d).join("applications"),
        _ => home().join(".local/share/applications"),
    }
}

pub fn desktop_file(app_id: &str) -> PathBuf {
    desktop_dir().join(format!("winbridge-{app_id}.desktop"))
}

/// Desktop Entry spec: strip control characters; escape for `Name=` values.
fn desktop_text(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().replace('\\', "\\\\")
}

/// Quote a path as one `Exec=` argument. `None` for characters that would need backslash escapes.
pub fn exec_quote(path: &str) -> Option<String> {
    if path.chars().any(|c| c.is_control() || "\"`$\\".contains(c)) {
        return None;
    }
    // `%` starts a field code (%f, %u); a literal one is written `%%`.
    Some(format!("\"{}\"", path.replace('%', "%%")))
}

/// Where the app's icon is saved: a PNG when the program has one, else a one-image `.ico`.
pub fn icon_files(paths: &Paths, app_id: &str) -> [PathBuf; 2] {
    let d = paths.data.join("icons");
    [d.join(format!("{app_id}.png")), d.join(format!("{app_id}.ico"))]
}

/// The largest image of an `.ico` file: as PNG data when it is stored as one (Vista and later), else as a
/// one-image `.ico`. Desktop shells and Qt's ICO reader show the first image, often the 16-pixel one.
/// Returns the bytes and whether they are a PNG.
pub fn best_icon(ico: &[u8]) -> Option<(Vec<u8>, bool)> {
    let le16 = |o: usize| ico.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let le32 = |o: usize| ico.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let count = le16(4)? as usize;
    let mut best: Option<(u32, u16, &[u8], &[u8])> = None;
    for i in 0..count {
        let e = ico.get(6 + i * 16..6 + i * 16 + 16)?;
        let side = |b: u8| if b == 0 { 256 } else { b as u32 };
        let area = side(e[0]) * side(e[1]);
        let (size, off) = (le32(6 + i * 16 + 8)? as usize, le32(6 + i * 16 + 12)? as usize);
        let Some(data) = ico.get(off..off.checked_add(size)?) else { continue };
        // The directory's bit count is often 0: a bitmap's own header (biBitCount) is what gets drawn.
        let bpp = match (data.starts_with(b"\x89PNG\r\n\x1a\n"), data.get(14..16), le16(6 + i * 16 + 6)?) {
            (false, Some(b), _) => u16::from_le_bytes([b[0], b[1]]),
            (true, _, 0) => 32,
            (_, _, b) => b,
        };
        if best.is_none_or(|(a, b, _, _)| (area, bpp) > (a, b)) {
            best = Some((area, bpp, e, data));
        }
    }
    let (_, _, entry, data) = best?;
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((data.to_vec(), true));
    }
    let mut one = vec![0, 0, 1, 0, 1, 0];
    one.extend_from_slice(&entry[..8]);
    one.extend_from_slice(&(data.len() as u32).to_le_bytes());
    one.extend_from_slice(&22u32.to_le_bytes());
    one.extend_from_slice(data);
    Some((one, false))
}

/// Save the program's own icon (from its PE resources). Returns None when it has none.
pub fn save_icon(paths: &Paths, app: &App) -> Option<PathBuf> {
    let f = File::open(&app.exe).ok()?;
    let pe = winbridge_pe::parse(&f).ok()?;
    let (data, png) = best_icon(&winbridge_pe::extract_icon(&f, &pe).ok()??)?;
    let [png_path, ico_path] = icon_files(paths, &app.id);
    let (path, other) = if png { (png_path, ico_path) } else { (ico_path, png_path) };
    std::fs::create_dir_all(path.parent()?).ok()?;
    // Temp file + rename: the shell reloads icons on change and must never see half a file.
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&tmp, data).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let _ = std::fs::remove_file(other);
    Some(path)
}

/// Write the app's menu entry. `show`: Some(true) in the menu, Some(false) hidden (`NoDisplay`: the
/// entry still gives the shell's dock and task list the program's name and icon), None as it was.
pub fn write_desktop_entry(paths: &Paths, app: &App, show: Option<bool>) -> Result<PathBuf> {
    // Same rule as Paths: an empty WINBRIDGE_HOME means the real XDG dirs.
    if std::env::var_os("WINBRIDGE_HOME").is_some_and(|h| !h.is_empty()) {
        // Test/portable mode: never touch the real desktop menu.
        return Ok(PathBuf::new());
    }
    let path = desktop_file(&app.id);
    let show = show.unwrap_or_else(|| !std::fs::read_to_string(&path).is_ok_and(|t| t.lines().any(|l| l == "NoDisplay=true")));
    let me = std::env::current_exe()?.to_str().and_then(exec_quote)
        .ok_or("winbridge's own path contains characters that are unsafe in a desktop entry")?;
    let icon = save_icon(paths, app)
        .map(|p| p.display().to_string())
        .filter(|p| !p.contains(['\n', '\\']))
        .unwrap_or_else(|| "application-x-ms-dos-executable".into());
    // Wine names X11 windows after the program file, lower case: `winemine.exe`.
    let wm_class = app.exe.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let body = format!(
        "[Desktop Entry]\nType=Application\nName={}\nComment=Windows application (WinBridge)\nExec={me} run --app {}\nIcon={icon}\nCategories=X-WinBridge;\nStartupWMClass={}\nTerminal=false\n{}",
        desktop_text(&app.name),
        app.id,
        desktop_text(&wm_class),
        if show { "" } else { "NoDisplay=true\n" },
        icon = icon,
    );
    // Atomic: two runs may write it at once, and the shell rereads entries as soon as they change.
    crate::util::write_text(&path, &body)?;
    Ok(path)
}

/// Delete an app: its prefix (only inside WinBridge's prefix directory), desktop entry and database row.
pub fn remove(paths: &Paths, app: &App, keep_prefix: bool, purge_logs: bool) -> Result<()> {
    refuse_root()?;
    let root = paths.prefixes().canonicalize().ok();
    let shared: Vec<String> = AppDb::load(paths)?.sharing_prefix(app).map(|a| a.id.clone()).collect();
    if !shared.is_empty() && !keep_prefix {
        eprintln!("keeping the prefix: it is shared with {}", shared.join(", "));
    }
    if !keep_prefix && shared.is_empty() && app.prefix.exists() {
        let p = app.prefix.canonicalize()?;
        let meta = std::fs::symlink_metadata(&app.prefix)?;
        let inside = root.as_ref().is_some_and(|r| p.starts_with(r) && p != *r);
        if !inside || meta.file_type().is_symlink() {
            return bail(format!("refusing to delete {}: it is not inside {}", p.display(), paths.prefixes().display()));
        }
        // Stop anything still running in the prefix before deleting it.
        if let Some(rt) = runtime::discover(paths).into_iter().next() {
            prefix::kill_server(&rt, &app.wineprefix());
        }
        // remove_dir_all does not follow symlinks (dosdevices/z: -> / is safe).
        std::fs::remove_dir_all(&p).ctx(|| format!("deleting {}", p.display()))?;
    }
    let [png, ico] = icon_files(paths, &app.id);
    for f in [desktop_file(&app.id), png, ico] {
        if f.exists() {
            std::fs::remove_file(&f)?;
        }
    }
    if purge_logs {
        let logs = paths.logs().join(&app.id);
        if logs.is_dir() {
            std::fs::remove_dir_all(&logs)?;
        }
    }
    AppDb::update(paths, |db| {
        db.apps.retain(|a| a.id != app.id);
        Ok(())
    })
}

/// Read a JSON file as untyped value (used by `configure --show`).
pub fn read_value(path: &Path) -> Result<serde_json::Value> {
    read_json::<serde_json::Value>(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking_skips_uninstallers() {
        let dir = std::env::temp_dir().join(format!("wb-rank-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("unins000.exe");
        let b = dir.join("Game.exe");
        std::fs::write(&a, vec![0u8; 5000]).unwrap();
        std::fs::write(&b, vec![0u8; 10]).unwrap();
        assert_eq!(rank_candidates(&[a, b.clone()]), vec![b]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Helper for `signals_reach_the_current_run_after_an_earlier_one` (it signals its own process).
    #[test]
    #[ignore = "helper, run in a child process"]
    fn signal_child() {
        if std::env::var_os("WB_SIGNAL_CHILD").is_none() {
            return;
        }
        let r = std::env::temp_dir().join(format!("wb-sig-{}", std::process::id()));
        let p = Paths { config: r.join("c"), data: r.join("d"), state: r.join("s"), cache: r.join("k") };
        // `redist install app a b`: the first run is over, the second (unconfined) is in progress,
        // so Ctrl-C belongs to the program and must not end WinBridge.
        forward_signals(&p, "first", false);
        set_current_run(None);
        forward_signals(&p, "second", false);
        for _ in 0..40 {
            unsafe { libc::kill(libc::getpid(), libc::SIGINT) };
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        println!("survived");
    }

    /// Helper for `termination_is_not_swallowed_without_a_run_record`.
    #[test]
    #[ignore = "helper, run in a child process"]
    fn signal_without_record_child() {
        if std::env::var_os("WB_SIGNAL_CHILD").is_none() {
            return;
        }
        let r = std::env::temp_dir().join(format!("wb-sig-norec-{}", std::process::id()));
        let p = Paths { config: r.join("c"), data: r.join("d"), state: r.join("s"), cache: r.join("k") };
        forward_signals(&p, "never-recorded", true);
        unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
        std::thread::sleep(std::time::Duration::from_secs(2));
        println!("survived");
    }

    #[test]
    fn termination_is_not_swallowed_without_a_run_record() {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "launch::tests::signal_without_record_child", "--ignored", "--nocapture"]).env("WB_SIGNAL_CHILD", "1");
        let set = term_signals();
        // SAFETY: sigprocmask is async-signal-safe; set is a plain copied value.
        unsafe {
            use std::os::unix::process::CommandExt;
            c.pre_exec(move || {
                libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
                Ok(())
            });
        }
        let o = c.output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert_eq!(o.status.code(), Some(128 + libc::SIGTERM), "{out}");
        assert!(!out.contains("survived"), "{out}");
    }

    #[test]
    fn signals_reach_the_current_run_after_an_earlier_one() {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "launch::tests::signal_child", "--ignored", "--nocapture"]).env("WB_SIGNAL_CHILD", "1");
        // The test harness's own threads must block the signals too, as every thread of winbridge does.
        let set = term_signals();
        // SAFETY: sigprocmask is async-signal-safe; set is a plain copied value.
        unsafe {
            use std::os::unix::process::CommandExt;
            c.pre_exec(move || {
                libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
                Ok(())
            });
        }
        let o = c.output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(o.status.success() && out.contains("survived"), "{:?}\n{out}", o.status);
    }

    #[test]
    fn logs_of_runs_started_in_the_same_second_are_kept() {
        let r = std::env::temp_dir().join(format!("wb-log-{}", std::process::id()));
        let p = Paths { config: r.join("c"), data: r.join("d"), state: r.join("s"), cache: r.join("k") };
        let a = Log::open(&p, "app", 1_000_000).unwrap();
        a.line("first run");
        let b = Log::open(&p, "app", 1_000_000).unwrap();
        b.line("second run");
        let text = std::fs::read_to_string(&a.path).unwrap();
        std::fs::remove_dir_all(&r).unwrap();
        assert!(text.contains("first run") && text.contains("second run"), "{text}");
    }

    /// ICO with (width, bpp, data) images, offsets after the directory.
    fn ico(images: &[(u8, u16, &[u8])]) -> Vec<u8> {
        let mut v = vec![0, 0, 1, 0, images.len() as u8, 0];
        let mut off = 6 + 16 * images.len() as u32;
        for (w, bpp, d) in images {
            v.extend_from_slice(&[*w, *w, 0, 0, 1, 0]);
            v.extend_from_slice(&bpp.to_le_bytes());
            v.extend_from_slice(&(d.len() as u32).to_le_bytes());
            v.extend_from_slice(&off.to_le_bytes());
            off += d.len() as u32;
        }
        for (_, _, d) in images {
            v.extend_from_slice(d);
        }
        v
    }


    #[test]
    fn prefix_usage_counts_processes_of_that_prefix() {
        let pfx = std::env::temp_dir().join(format!("wb-usage-{}/pfx", std::process::id()));
        let none = prefix_usage(&pfx);
        assert_eq!(none, (0, 0));
        // Proton's form: a trailing slash.
        let mut child = Command::new("sleep").arg("30").env("WINEPREFIX", format!("{}/", pfx.display())).spawn().unwrap();
        let mut other = Command::new("sleep").arg("30").env("WINEPREFIX", format!("{}x", pfx.display())).spawn().unwrap();
        let (procs, pss) = prefix_usage(&pfx);
        let _ = child.kill();
        let _ = other.kill();
        let _ = (child.wait(), other.wait());
        assert_eq!(procs, 1, "only the process of this prefix");
        assert!(pss > 0);
    }
    #[test]
    fn best_icon_takes_the_largest_image() {
        let png: &[u8] = b"\x89PNG\r\n\x1a\nrest";
        // 256 px (width byte 0) stored as PNG beats 16 px and 32 px bitmaps: saved as plain PNG data.
        assert_eq!(best_icon(&ico(&[(16, 32, b"aa"), (0, 32, png), (32, 32, b"bb")])), Some((png.to_vec(), true)));
        // Bitmaps only: a one-image ICO of the largest, then the deepest.
        let (one, is_png) = best_icon(&ico(&[(16, 32, b"small"), (48, 8, b"low"), (48, 32, b"deep")])).unwrap();
        assert!(!is_png);
        assert_eq!(one, ico(&[(48, 32, b"deep")]));
        // Directory bit counts of 0: the bitmap header's biBitCount (bytes 14..16) decides.
        let bmp = |bits: u8| [&[40, 0, 0, 0, 48, 0, 0, 0, 96, 0, 0, 0, 1, 0, bits, 0][..], b"pixels"].concat();
        let (one, _) = best_icon(&ico(&[(48, 0, &bmp(4)), (48, 0, &bmp(32)), (48, 0, &bmp(8))])).unwrap();
        assert_eq!(one, ico(&[(48, 0, &bmp(32))]));
        // Truncated or empty files give nothing instead of panicking.
        assert_eq!(best_icon(&[0, 0, 1, 0, 5, 0]), None);
        let mut cut = ico(&[(32, 32, b"data")]);
        cut.truncate(cut.len() - 1);
        assert_eq!(best_icon(&cut), None);
    }
    /// Two runs in one prefix where either is sandboxed would mean two wineservers on the same files.
    #[test]
    fn sandboxed_runs_do_not_share_a_live_prefix() {
        let r = std::env::temp_dir().join(format!("wb-conflict-{}", std::process::id()));
        let p = Paths { config: r.join("c"), data: r.join("d"), state: r.join("s"), cache: r.join("k") };
        let app = |id: &str| App {
            id: id.into(),
            name: id.into(),
            exe: "/x.exe".into(),
            prefix: r.join("shared"),
            kind: AppKind::Application,
            arch: "x86-64".into(),
            settings: Settings::default(),
            installed_from: None,
            created: 0,
            last_run: None,
        };
        let (a, b) = (app("a"), app("b"));
        AppDb { apps: vec![a.clone(), b.clone()] }.save(&p).unwrap();
        let me = std::process::id();
        let live = |confined| Running { pid: me, confined, runtime: "w".into(), wineprefix: a.wineprefix(), started: 0, start_ticks: proc_start(me).unwrap() };
        // The lock alone refuses a second sandboxed run, even before any run record exists.
        let held = lock_prefix(&b, true).unwrap();
        assert!(held.is_some() && lock_prefix(&b, false).unwrap().is_none() && lock_prefix(&b, true).unwrap().is_none());
        // Unlock, not drop: a child spawned by a parallel test may still hold a copy of the fd.
        held.unwrap().unlock().unwrap();
        let shared = lock_prefix(&b, false).unwrap();
        assert!(lock_prefix(&b, false).unwrap().is_some() && lock_prefix(&b, true).unwrap().is_none());
        shared.unwrap().unlock().unwrap();
        let first = RunFile::create(&p, "a", live(false)).unwrap();
        let unconfined_pair = prefix_conflict(&p, &b, false).unwrap();
        let sandboxed_second = prefix_conflict(&p, &b, true).unwrap();
        // A newer record of the same app survives the older run ending.
        let second = RunFile::create(&p, "a", Running { pid: 1, ..live(true) }).unwrap();
        drop(first);
        let still_recorded = p.state.join("running/a.json").exists();
        drop(second);
        let removed = !p.state.join("running/a.json").exists();
        std::fs::remove_dir_all(&r).unwrap();
        assert_eq!(unconfined_pair, None, "unconfined runs share one wineserver");
        assert_eq!(sandboxed_second.as_deref(), Some("a"));
        assert!(still_recorded && removed);
    }

    #[test]
    fn failed_stop_leaves_no_stopped_marker() {
        let r = std::env::temp_dir().join(format!("wb-stopfail-{}", std::process::id()));
        let p = Paths { config: r.join("c"), data: r.join("d"), state: r.join("s"), cache: r.join("k") };
        let me = std::process::id();
        let run = Running { pid: me, confined: false, runtime: "no-such-runtime".into(), wineprefix: r.join("pfx"), started: 0, start_ticks: proc_start(me).unwrap() };
        let _f = RunFile::create(&p, "app", run).unwrap();
        let res = stop(&p, "app");
        let marker = p.state.join("running/app.stopped").exists();
        drop(_f);
        std::fs::remove_dir_all(&r).unwrap();
        assert!(res.is_err());
        assert!(!marker, "the run would later be recorded as stopped by the user");
    }

    #[test]
    fn exec_paths_are_quoted_and_escaped() {
        assert_eq!(exec_quote("/opt/100% free/winbridge").as_deref(), Some("\"/opt/100%% free/winbridge\""));
        for bad in ["/a\"b", "/a$b", "/a`b", "/a\\b", "/a\nb"] {
            assert!(exec_quote(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn desktop_text_strips_control() {
        assert_eq!(desktop_text("a\nb\\c"), "ab\\\\c");
    }

    #[test]
    fn proc_start_identifies_processes() {
        let me = std::process::id();
        let t = proc_start(me).expect("own start time");
        assert!(pid_alive(me, t));
        assert!(!pid_alive(me, t + 1), "a different start time means a reused PID");
        assert!(proc_start(u32::MAX).is_none());
    }

    #[test]
    fn probe_is_valid() {
        assert_eq!(installer_probe().arch, winbridge_pe::Arch::X86_64);
    }

    #[test]
    fn exec_actions() {
        let dir = std::env::temp_dir().join(format!("wb-exec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let action = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            exec_action(&p, &analyze::classify(&p).unwrap())
        };
        let mut msi = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        msi.resize(512, 0);
        assert_eq!(action("setup.msi", &msi), ExecAction::Install);
        let mut dos = vec![0u8; 128];
        dos[..2].copy_from_slice(b"MZ");
        dos[0x3c] = 0x40;
        assert!(matches!(action("game.exe", &dos), ExecAction::Refuse(m) if m.contains("DOS")));
        assert!(matches!(action("notes.txt", b"hello"), ExecAction::Refuse(m) if m.contains("not a Windows program")));
        for (dll, exe) in [("x86_64-windows/kernelbase.dll", "x86_64-windows/cmd.exe"), ("i386-windows/kernelbase.dll", "i386-windows/cmd.exe")] {
            let (dll, exe) = (Path::new("/usr/lib/wine").join(dll), Path::new("/usr/lib/wine").join(exe));
            if !dll.exists() || !exe.exists() {
                continue; // Wine not installed
            }
            match exec_action(&dll, &analyze::classify(&dll).unwrap()) {
                ExecAction::Refuse(m) => assert!(m.contains("Windows DLL") && m.contains("winbridge inspect"), "{m}"),
                other => panic!("{other:?}"),
            }
            assert_eq!(exec_action(&exe, &analyze::classify(&exe).unwrap()), ExecAction::Run);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
