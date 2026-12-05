use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use winbridge::analyze::{self, DepStatus, FileKind};
use winbridge::config::{validate_settings, AppDb, AppKind, Config};
use winbridge::launch::{self, Options};
use winbridge::paths::Paths;
use winbridge::util::{bail, confirm, human_size, iso_time, Result};
use winbridge::{runtime, system, update};

#[derive(Parser)]
#[command(name = "winbridge", version, about = "Run Windows programs on Linux like native ones")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run a Windows program (creates its prefix on first use)
    Run {
        /// Program file (.exe or .msi)
        file: Option<PathBuf>,
        /// Run a registered application by ID or name instead of a file
        #[arg(long, conflicts_with = "prefix_of")]
        app: Option<String>,
        /// Run FILE inside another application's prefix (e.g. a redistributable installer)
        #[arg(long)]
        prefix_of: Option<String>,
        /// Echo the program's and Wine's output to the terminal
        #[arg(short, long)]
        verbose: bool,
        /// Return as soon as the started process exits (do not wait for its children)
        #[arg(long)]
        no_wait: bool,
        /// Arguments for the program (after --)
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Register a program without starting it (its prefix is created on first run)
    Add {
        file: PathBuf,
        #[arg(long)]
        name: Option<String>,
    },
    /// Open a file the way a double-click does: installers are installed, programs run
    Open { file: PathBuf },
    /// Run an installer in a new prefix and register the installed program
    Install {
        file: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[arg(short, long)]
        verbose: bool,
        /// Arguments for the installer, e.g. silent-install switches (after --)
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Analyze a Windows file: architecture, subsystem, installer type, dependencies
    Inspect {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// List registered applications
    List {
        #[arg(long)]
        json: bool,
    },
    /// Running applications: processes in their prefix, uptime and memory (PSS)
    Ps {
        #[arg(long)]
        json: bool,
    },
    /// List compatibility runtimes; remove or clean up ones WinBridge downloaded
    Runtimes {
        #[arg(long)]
        json: bool,
        /// Delete a WinBridge-installed runtime (refused while anything uses it)
        #[arg(long, value_name = "ID")]
        remove: Option<String>,
        /// Delete every WinBridge-installed runtime no app, default or live run uses
        #[arg(long)]
        gc: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// Install Microsoft redistributables into an app's prefix (Authenticode-verified)
    Redist {
        #[command(subcommand)]
        cmd: RedistCmd,
    },
    /// Manage compatibility profiles
    Profiles {
        #[command(subcommand)]
        cmd: ProfileCmd,
    },
    /// Check for runtime/kernel package updates; download GE-Proton
    Update {
        /// Download and install a GE-Proton release (latest unless --tag)
        #[arg(long)]
        proton_ge: bool,
        #[arg(long, requires = "proton_ge")]
        tag: Option<String>,
        /// List Wine versions available from the Arch Linux Archive
        #[arg(long)]
        list_wine: bool,
        /// Install a Wine version from the Arch Linux Archive (e.g. 11.22), signature-checked
        #[arg(long, value_name = "VERSION")]
        wine: Option<String>,
    },
    /// Show or change application or global settings
    Configure(Box<ConfigureArgs>),
    /// Show run history and logs
    Logs {
        /// Application ID or name (latest log); omit to list recent sessions
        app: Option<String>,
        /// Lines to print from the end of the log
        #[arg(short = 'n', long, default_value_t = 80)]
        lines: usize,
        #[arg(long)]
        json: bool,
    },
    /// Check the system: kernel, binfmt, runtimes, drivers, backups
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Stop a running application (all its processes)
    Stop { app: String },
    /// Remove an application and its prefix
    Remove {
        app: String,
        /// Keep the prefix directory (only unregister)
        #[arg(long)]
        keep_prefix: bool,
        #[arg(long)]
        purge_logs: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// Back up kernels, initramfs, modules and boot loader (root)
    Backup {
        /// Verify a backup's checksums (latest if no directory given)
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        verify: Option<String>,
        #[arg(long)]
        list: bool,
        /// With --list: print JSON
        #[arg(long, requires = "list")]
        json: bool,
    },
    /// Show what a restore would do; with --apply, restore from a backup (root)
    Restore {
        /// Backup directory (latest if omitted)
        dir: Option<PathBuf>,
        /// kernel, grub, efi or all
        #[arg(long, default_value = "kernel")]
        scope: String,
        #[arg(long)]
        apply: bool,
    },
    /// Print the recovery guide and the state of this system's backups
    Recovery {
        /// Only print where the guide and backups are
        #[arg(long)]
        path: bool,
    },
    /// Show or change kernel integration (binfmt_misc handler for ./program.exe)
    Integrate {
        /// Register the binfmt_misc handler (root)
        #[arg(long, conflicts_with = "disable")]
        enable: bool,
        /// Unregister it and restore Wine's rule (root)
        #[arg(long)]
        disable: bool,
        /// Double-click association for .exe/.msi in this user's desktop: on or off (without sudo)
        #[arg(long, conflicts_with_all = ["enable", "disable"])]
        desktop: Option<String>,
        /// Hyprland (Lua config): center floating Windows program windows: on or off
        // Per user (refuses root) while --enable/--disable need root: together they would half-apply.
        #[arg(long, conflicts_with_all = ["enable", "disable"])]
        hyprland: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Optional kernel module that recognises PE/MSI files at execve (DKMS)
    Kmod {
        #[command(subcommand)]
        cmd: KmodCmd,
    },
}

#[derive(Subcommand)]
enum KmodCmd {
    /// Show module, DKMS, taint, lockdown and fallback state (no root needed)
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Show the install plan; with --apply, build with DKMS and load the module (root)
    Install {
        #[arg(long)]
        apply: bool,
    },
    /// Show the removal plan; with --apply, unload and remove the module (root)
    Remove {
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum RedistCmd {
    /// List available redistributables
    List,
    /// Download, verify and install redistributables into an app's prefix
    Install {
        app: String,
        /// IDs from `winbridge redist list`
        #[arg(required = true)]
        ids: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ProfileCmd {
    /// List installed profiles
    List {
        #[arg(long)]
        json: bool,
    },
    /// Add profiles from a local JSON file (one profile or a list)
    Add {
        file: PathBuf,
        #[arg(long)]
        force: bool,
    },
    /// Delete a profile by name
    Remove { name: String },
    /// Show which profiles apply to a program
    Match { file: PathBuf },
    /// Validate profile files and merge them into one bundle for publishing
    Bundle {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Download profiles; requires --sha256, or --sig with --keyring
    Import {
        url: String,
        /// Expected SHA-256 of the file (from a trusted source)
        #[arg(long, conflicts_with = "sig")]
        sha256: Option<String>,
        /// URL of a detached OpenPGP signature
        #[arg(long, requires = "keyring")]
        sig: Option<String>,
        /// Binary OpenPGP keyring with the publisher's key (`gpg --export KEY > file`)
        #[arg(long)]
        keyring: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
}

#[derive(clap::Args)]
struct ConfigureArgs {
    /// Application ID or name; omit with --global
    app: Option<String>,
    #[arg(long, conflicts_with = "app")]
    global: bool,
    /// Runtime ID, or "auto"
    #[arg(long)]
    runtime: Option<String>,
    /// DLL override NAME=MODE (MODE: n, b, n,b, b,n, or empty to disable)
    #[arg(long = "dll", value_name = "NAME=MODE", conflicts_with = "global")]
    dlls: Vec<String>,
    #[arg(long = "remove-dll", value_name = "NAME", conflicts_with = "global")]
    remove_dlls: Vec<String>,
    #[arg(long = "env", value_name = "KEY=VALUE", conflicts_with = "global")]
    envs: Vec<String>,
    #[arg(long = "unset-env", value_name = "KEY", conflicts_with = "global")]
    unset_envs: Vec<String>,
    /// Program argument (repeatable; replaces the saved list)
    #[arg(long = "arg", allow_hyphen_values = true, conflicts_with = "global")]
    args: Vec<String>,
    #[arg(long, conflicts_with = "global")]
    clear_args: bool,
    /// on, off, or default
    #[arg(long)]
    sandbox: Option<String>,
    /// Confinement: none, bwrap, or default (bubblewrap namespaces)
    #[arg(long)]
    isolation: Option<String>,
    /// Network access under bwrap: on, off, or default
    #[arg(long)]
    network: Option<String>,
    /// Game controllers inside the bwrap sandbox: on, off, or default
    #[arg(long, conflicts_with = "global")]
    controllers: Option<String>,
    /// Use another application's prefix (saves disk space; settings stay separate)
    #[arg(long, value_name = "APP", conflicts_with = "global")]
    share_prefix_with: Option<String>,
    /// Program to start (host path, e.g. inside the prefix's drive_c)
    #[arg(long, conflicts_with = "global")]
    exe: Option<PathBuf>,
    #[arg(long, conflicts_with = "global")]
    name: Option<String>,
    /// Open Wine's configuration dialog for this app's prefix
    #[arg(long, conflicts_with = "global")]
    winecfg: bool,
    /// Global: WINEDEBUG value (e.g. -all; values start with - or +)
    #[arg(long, requires = "global", conflicts_with = "app", allow_hyphen_values = true)]
    wine_debug: Option<String>,
    /// Global: prefer Proton for Direct3D programs (on/off)
    #[arg(long, requires = "global", conflicts_with = "app")]
    prefer_proton: Option<String>,
    /// Global: wait for all prefix processes after a run (on/off)
    #[arg(long, requires = "global", conflicts_with = "app")]
    wait: Option<String>,
    /// Global: look of Windows programs: windows11 (Windows 11 colours and font, applied to each
    /// prefix on its next run; sandboxed prefixes only when created) or wine (leave new prefixes as
    /// Wine makes them)
    #[arg(long, requires = "global", conflicts_with = "app")]
    theme: Option<String>,
    #[arg(long)]
    json: bool,
}

fn on_off(v: &str) -> Result<bool> {
    match v {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        _ => bail(format!("expected on or off, got '{v}'")),
    }
}

fn kv(s: &str) -> Result<(String, String)> {
    s.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())).ok_or_else(|| format!("expected KEY=VALUE, got '{s}'").into())
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn opts(args: Vec<String>, verbose: bool, no_wait: bool) -> Options {
    Options { args, verbose, wait_all: if no_wait { Some(false) } else { None }, ..Default::default() }
}

fn cmd_run(paths: &Paths, cfg: &Config, file: Option<PathBuf>, app: Option<String>, prefix_of: Option<String>, o: Options) -> Result<i32> {
    launch::refuse_root()?;
    let db = AppDb::load(paths)?;
    match (file, app, prefix_of) {
        (None, Some(key), _) => {
            let a = db.find(&key)?.clone();
            launch::launch(paths, cfg, &a, &a.exe.clone(), &o)
        }
        (Some(f), None, Some(key)) => {
            let a = db.find(&key)?.clone();
            launch::launch(paths, cfg, &a, &launch::absolute(&f)?, &o)
        }
        (Some(f), None, None) => {
            let a = launch::app_for(paths, &f, AppKind::Application)?;
            launch::launch(paths, cfg, &a, &a.exe.clone(), &o)
        }
        _ => bail("give a program file, or --app <id>"),
    }
}

fn cmd_inspect(paths: &Paths, cfg: &Config, file: &Path, json: bool) -> Result<()> {
    let file = launch::absolute(file)?;
    let kind = analyze::classify(&file)?;
    let installer = analyze::looks_like_installer(&file, &kind);
    let rts = runtime::discover(paths);
    let db = AppDb::load(paths)?;
    let app = db.by_exe(&file).or_else(|| db.apps.iter().find(|a| file.starts_with(a.wineprefix())));
    let (deps, selection) = match &kind {
        FileKind::Pe(pe) => {
            let sel = runtime::select(&rts, app.and_then(|a| a.settings.runtime.as_deref()), cfg, pe, installer);
            let rt = sel.as_ref().ok().map(|s| &s.runtime);
            (analyze::resolve(pe, &file, rt, app.map(|a| a.wineprefix()).as_deref()), Some(sel))
        }
        _ => (vec![], None),
    };
    if json {
        let sel = selection.as_ref().map(|s| match s {
            Ok(s) => serde_json::json!({"runtime": s.runtime.id, "reason": s.reason}),
            Err(e) => serde_json::json!({"error": e.to_string()}),
        });
        return print_json(&serde_json::json!({
            "file": file, "kind": kind, "installer": installer, "dependencies": deps,
            "runtime": sel, "registered_app": app.map(|a| &a.id),
        }));
    }
    println!("file:        {}", file.display());
    match &kind {
        FileKind::Msi => println!("type:        Windows Installer package (.msi)"),
        FileKind::Dos => println!("type:        16-bit DOS program (not runnable with Wine; use DOSBox)"),
        FileKind::Other => println!("type:        not a Windows program"),
        FileKind::Pe(pe) => {
            println!("type:        PE{} {}", if pe.bits == 64 { "32+" } else { "32" }, if pe.is_dll { "DLL" } else { "executable" });
            println!("arch:        {} (machine {:#06x})", pe.arch.as_str(), pe.machine);
            println!("subsystem:   {} {}.{}", pe.subsystem.as_str(), pe.subsystem_version.0, pe.subsystem_version.1);
            println!("built:       {}", iso_time(pe.timestamp as u64));
            if pe.is_dotnet {
                println!(".NET:        yes (needs Wine Mono: `winbridge redist install <app> mono`)");
            }
            if let Some(i) = pe.installer {
                println!("installer:   {}", i.as_str());
            } else if installer {
                println!("installer:   probably (by file name)");
            }
            if pe.requires_admin {
                println!("manifest:    requests administrator (Wine grants this inside the prefix only)");
            }
            if pe.overlay_size > 0 {
                println!("overlay:     {} appended data", human_size(pe.overlay_size));
            }
            println!("sections:    {}", pe.sections.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(" "));
            match selection {
                Some(Ok(s)) => println!("runtime:     {} {} ({})", s.runtime.id, s.runtime.version, s.reason),
                Some(Err(e)) => println!("runtime:     none: {e}"),
                None => {}
            }
            let missing = deps.iter().filter(|d| d.status == DepStatus::Missing).count();
            println!("imports:     {} DLLs, {} missing", deps.len(), missing);
            for d in &deps {
                let tag = match d.status {
                    DepStatus::AppDir => "app-dir",
                    DepStatus::Prefix => "prefix",
                    DepStatus::Builtin => "builtin",
                    DepStatus::ApiSet => "api-set",
                    DepStatus::Missing => "MISSING",
                };
                let via = if d.needed_by.eq_ignore_ascii_case(file.file_name().unwrap_or_default().to_str().unwrap_or("")) {
                    String::new()
                } else {
                    format!("  (needed by {})", d.needed_by)
                };
                println!("  {tag:8} {}{via}", d.name);
                if let Some(h) = &d.hint {
                    println!("           {h}");
                }
            }
        }
    }
    if let Some(a) = app {
        println!("registered:  {} ({})", a.name, a.id);
    }
    Ok(())
}

fn cmd_configure(paths: &Paths, a: ConfigureArgs) -> Result<()> {
    if a.global {
        let mut cfg = Config::load_unchecked(paths)?;
        let before = serde_json::to_value(&cfg)?;
        if let Some(r) = a.runtime {
            cfg.default_runtime = if r == "auto" { None } else { Some(r) };
        }
        if let Some(s) = a.sandbox {
            cfg.sandbox = on_off(&s)?;
        }
        if let Some(d) = a.wine_debug {
            cfg.wine_debug = d;
        }
        if let Some(p) = a.prefer_proton {
            cfg.prefer_proton_for_games = on_off(&p)?;
        }
        if let Some(w) = a.wait {
            cfg.wait_for_prefix = on_off(&w)?;
        }
        if let Some(i) = a.isolation {
            if !winbridge::config::ISOLATION_MODES.contains(&i.as_str()) {
                return bail(format!("invalid isolation '{i}' (use none or bwrap)"));
            }
            if i == "bwrap" && !winbridge::sandbox::usable() {
                return bail("bubblewrap isolation is not usable here (bwrap missing or user namespaces disabled)");
            }
            cfg.isolation = i;
        }
        if let Some(n) = a.network {
            cfg.network = on_off(&n)?;
        }
        if let Some(t) = a.theme {
            if !winbridge::prefix::THEMES.contains(&t.as_str()) {
                return bail(format!("invalid theme '{t}' (use windows11 or wine)"));
            }
            cfg.theme = t;
        }
        if let Some(id) = &cfg.default_runtime {
            if !runtime::discover(paths).iter().any(|r| &r.id == id) {
                return bail(format!("runtime '{id}' not found (see `winbridge runtimes`)"));
            }
        }
        if serde_json::to_value(&cfg)? != before {
            cfg.save(paths)?;
        }
        return print_json(&cfg);
    }
    let key = a.app.ok_or("give an application ID/name, or --global")?;
    if a.isolation.as_deref() == Some("bwrap") && !winbridge::sandbox::usable() {
        return bail("bubblewrap isolation is not usable here (bwrap missing or user namespaces disabled)");
    }
    let mut note = None;
    let app = AppDb::update(paths, |db| {
    let id = db.find(&key)?.id.clone();
    let shared_prefix = match &a.share_prefix_with {
        Some(k) => {
            let other = db.find(k)?;
            if other.id == id {
                return bail("an application cannot share a prefix with itself");
            }
            Some(other.prefix.clone())
        }
        None => None,
    };
    let app = db.get_mut(&id).ok_or("app vanished")?;
    if let Some(p) = shared_prefix {
        if launch::running(paths, &app.id).is_some() {
            return bail("stop the application before moving it to another prefix");
        }
        if app.prefix.exists() && app.prefix != p {
            note = Some(format!("previous prefix left on disk: {} (delete it yourself if unneeded)", app.prefix.display()));
        }
        app.prefix = p;
    }
    let s = &mut app.settings;
    if let Some(i) = a.isolation {
        s.isolation = if i == "default" { None } else { Some(i) };
    }
    if let Some(n) = a.network {
        s.network = if n == "default" { None } else { Some(on_off(&n)?) };
    }
    if let Some(c) = a.controllers {
        s.controllers = if c == "default" { None } else { Some(on_off(&c)?) };
    }
    if let Some(r) = a.runtime {
        if r != "auto" && !runtime::discover(paths).iter().any(|x| x.id == r) {
            return bail(format!("runtime '{r}' not found (see `winbridge runtimes`)"));
        }
        s.runtime = if r == "auto" { None } else { Some(r) };
    }
    for d in &a.dlls {
        let (k, v) = kv(d)?;
        s.dll_overrides.insert(k.trim_end_matches(".dll").to_string(), v);
    }
    for d in &a.remove_dlls {
        s.dll_overrides.remove(d.trim_end_matches(".dll"));
    }
    for e in &a.envs {
        let (k, v) = kv(e)?;
        s.env.insert(k, v);
    }
    for k in &a.unset_envs {
        s.env.remove(k);
    }
    if a.clear_args {
        s.args.clear();
    }
    if !a.args.is_empty() {
        s.args = a.args.clone();
    }
    if let Some(sb) = a.sandbox {
        s.sandbox = if sb == "default" { None } else { Some(on_off(&sb)?) };
    }
    validate_settings(s)?;
    if let Some(exe) = a.exe {
        let exe = launch::absolute(&exe)?;
        if !matches!(analyze::classify(&exe)?, FileKind::Pe(_)) {
            return bail(format!("{} is not a Windows program", exe.display()));
        }
        app.exe = exe;
        app.kind = AppKind::Application;
    }
    if let Some(n) = a.name {
        app.name = n;
    }
    Ok(app.clone())
    })?;
    if let Some(n) = note {
        eprintln!("{n}");
    }
    if app.kind == AppKind::Application && launch::desktop_file(&app.id).exists() {
        launch::write_desktop_entry(paths, &app, None)?;
    }
    if a.winecfg {
        let cfg = Config::load(paths)?;
        let rt = runtime::discover(paths).into_iter().find(|r| Some(&r.id) == app.settings.runtime.as_ref()).or_else(|| runtime::discover(paths).into_iter().next()).ok_or("no runtime")?;
        winbridge::launch::refuse_root()?;
        // Host winecfg starts a Wine server; not while a sandboxed run has its own on this prefix.
        let _lock = winbridge::launch::lock_prefix(&app, false)?.ok_or("a sandboxed run is using this prefix; wait for it to end")?;
        let st = std::process::Command::new(&rt.wine).arg("winecfg").envs(winbridge::prefix::base_env(&rt, &app.wineprefix(), &cfg.wine_debug)).status()?;
        eprintln!("winecfg exited: {st}");
    }
    if a.json {
        return print_json(&app);
    }
    println!("{} ({})", app.name, app.id);
    println!("  program:  {}", app.exe.display());
    println!("  prefix:   {}", app.wineprefix().display());
    println!("  settings: {}", serde_json::to_string(&app.settings)?);
    Ok(())
}

fn cmd_logs(paths: &Paths, app: Option<String>, lines: usize, json: bool) -> Result<()> {
    let hist = launch::history(paths);
    match app {
        None => {
            let recent: Vec<_> = hist.iter().rev().take(30).collect();
            if json {
                return print_json(&recent);
            }
            if recent.is_empty() {
                println!("no runs recorded yet");
            }
            for s in recent {
                let outcome = match (&s.error, s.exit_code, s.signal) {
                    _ if s.stopped => "stopped by user".to_string(),
                    (Some(e), _, _) => format!("error: {e}"),
                    (_, Some(c), _) => format!("exit {c}"),
                    (_, _, Some(sig)) => format!("signal {sig}"),
                    _ => "?".into(),
                };
                println!("{}  {:>5}s  {:<28} {:<14} {}", iso_time(s.started), s.ended.saturating_sub(s.started), s.app, s.runtime, outcome);
                println!("    {}", s.log.display());
            }
            Ok(())
        }
        Some(key) => {
            let db = AppDb::load(paths)?;
            let id = db.find(&key).map(|a| a.id.clone()).unwrap_or(key);
            let s = hist.iter().rev().find(|s| s.app == id).ok_or_else(|| format!("no runs recorded for '{id}'"))?;
            if json {
                return print_json(s);
            }
            let text = std::fs::read_to_string(&s.log).map_err(|e| format!("{}: {e}", s.log.display()))?;
            let all: Vec<&str> = text.lines().collect();
            println!("== {} ==", s.log.display());
            for l in &all[all.len().saturating_sub(lines)..] {
                println!("{l}");
            }
            Ok(())
        }
    }
}

fn latest_backup() -> Result<PathBuf> {
    system::backups().pop().ok_or_else(|| format!("no backups in {}", system::BACKUP_ROOT).into())
}

fn cmd_kmod(cmd: KmodCmd) -> Result<()> {
    use winbridge::kmod;
    let (what, apply) = match cmd {
        KmodCmd::Status { json } => return kmod_status(json),
        KmodCmd::Install { apply } => ("kmod install --apply", apply),
        KmodCmd::Remove { apply } => ("kmod remove --apply", apply),
    };
    let facts = kmod::facts();
    let install = what.starts_with("kmod install");
    let plan = if install { kmod::install_plan(&facts) } else { kmod::remove_plan(&facts) };
    if plan.is_empty() {
        println!("nothing to remove: {} is not loaded or installed", kmod::MODULE);
        return Ok(());
    }
    if !apply {
        println!("plan ({}):", if install { "install" } else { "remove" });
        for s in &plan {
            println!("  {s}");
        }
        if install {
            let b = kmod::backups_for(&facts.running);
            match b.last() {
                Some(d) => println!("now: backup for {} found: {} (checksums are verified with --apply)", facts.running, d.display()),
                None => println!("now: no backup for the running kernel {}; --apply will refuse. Create one: sudo winbridge backup", facts.running),
            }
        }
        println!("dry run. Re-run with --apply as root: sudo winbridge {what}");
        return Ok(());
    }
    // A half-done install is undone by remove; a half-done removal by installing again.
    let undo = if install { "sudo winbridge kmod remove --apply" } else { "sudo winbridge kmod install --apply" };
    kmod::apply(what, &plan, &facts, undo)?;
    println!("done");
    Ok(())
}

fn kmod_status(json: bool) -> Result<()> {
    let s = winbridge::kmod::status();
    if json {
        return print_json(&s);
    }
    let yn = |b: bool| if b { "yes" } else { "no" };
    let opt = |o: &Option<String>| o.clone().unwrap_or_else(|| "(not available)".into());
    println!("module {} {}", s.module, s.version);
    println!("loaded:          {} ({})", yn(s.loaded), winbridge::kmod::SYS_MODULE);
    println!("interpreter:     {}", opt(&s.interpreter));
    println!("dkms:            {}", if s.dkms_installed { "installed" } else { "not installed" });
    for e in &s.dkms {
        println!("  {}/{} {} {} {}", e.module, e.version, e.kernel.as_deref().unwrap_or("-"), e.state, e.note);
    }
    println!("sources:         {} ({:?})", s.sources, s.sources_state);
    println!("autoload:        {} ({})", yn(s.autoload), s.autoload_file);
    println!("kernels:");
    for k in &s.kernels {
        println!(
            "  {:<22} {:<10} headers: {:<3} dkms: {}{}",
            k.kernel.version,
            k.kernel.pkgbase,
            yn(k.kernel.headers),
            k.dkms.as_deref().unwrap_or("none"),
            if k.kernel.running { "  (running)" } else { "" }
        );
    }
    match s.tainted {
        Some(0) => println!("kernel tainted:  no (0)"),
        Some(t) => {
            println!("kernel tainted:  {t} [{}]", s.taint_flags);
            for n in &s.taint_notes {
                println!("  {n}");
            }
        }
        None => println!("kernel tainted:  (unreadable)"),
    }
    println!("lockdown:        {}", opt(&s.lockdown));
    println!("sig_enforce:     {}", s.sig_enforce.map(|b| if b { "Y (unsigned modules refused)" } else { "N" }).unwrap_or("(not available)"));
    println!("secure boot:     {}", s.secure_boot.map(|b| if b { "on" } else { "off" }).unwrap_or("(unknown)"));
    let f = &s.fallback_binfmt;
    println!(
        "fallback rule:   binfmt_misc '{}' {}{}",
        system::BINFMT_NAME,
        if f.enabled { "enabled" } else if f.registered { "registered, disabled" } else { "not registered" },
        if f.persistent { ", persistent" } else { "" }
    );
    Ok(())
}

fn real_main() -> Result<i32> {
    let paths = Paths::detect();
    let argv0 = std::env::args_os().next().unwrap_or_default();
    // binfmt_misc entry point: argv = [winbridge-exec, <program>, <args>...]
    if Path::new(&argv0).file_name().is_some_and(|n| n == "winbridge-exec") {
        let mut it = std::env::args_os().skip(1);
        let file = PathBuf::from(it.next().ok_or("winbridge-exec: no program given")?);
        let args = it.map(|a| a.to_string_lossy().into_owned()).collect();
        let cfg = Config::load(&paths)?;
        let kind = analyze::classify(&file)?;
        return match launch::exec_action(&file, &kind) {
            launch::ExecAction::Refuse(msg) => {
                eprintln!("winbridge: {msg}");
                Ok(126)
            }
            launch::ExecAction::Install => {
                let app = launch::install(&paths, &cfg, &file, None, &opts(args, false, false))?;
                println!("{} ({})\n  program: {}\n  run:     winbridge run --app {}", app.name, app.id, app.exe.display(), app.id);
                Ok(0)
            }
            launch::ExecAction::Run => cmd_run(&paths, &cfg, Some(file), None, None, opts(args, false, false)),
        };
    }
    let cli = Cli::parse();
    // Only these read the global settings. The others (doctor, backup, restore, recovery, kmod, ...)
    // must keep working with a broken config.json; doctor reports it.
    let cfg = match &cli.cmd {
        Cmd::Run { .. } | Cmd::Open { .. } | Cmd::Install { .. } | Cmd::Inspect { .. } | Cmd::Runtimes { .. } | Cmd::Redist { .. } => Config::load(&paths)?,
        _ => Config::default(),
    };
    match cli.cmd {
        Cmd::Run { file, app, prefix_of, verbose, no_wait, args } => {
            return cmd_run(&paths, &cfg, file, app, prefix_of, opts(args, verbose, no_wait));
        }
        Cmd::Add { file, name } => {
            launch::refuse_root()?;
            let mut app = launch::app_for(&paths, &file, AppKind::Application)?;
            if let Some(n) = name {
                app = AppDb::update(&paths, |db| {
                    let a = db.get_mut(&app.id).ok_or("app vanished")?;
                    a.name = n;
                    Ok(a.clone())
                })?;
            }
            if app.kind == AppKind::Application {
                launch::write_desktop_entry(&paths, &app, Some(true))?;
            }
            println!("{} ({})\n  run: winbridge run --app {}", app.name, app.id, app.id);
        }
        Cmd::Open { file } => {
            // Started from a file manager: no terminal, so report through notifications.
            let result = (|| -> Result<i32> {
                let kind = analyze::classify(&launch::absolute(&file)?)?;
                if analyze::looks_like_installer(&file, &kind) {
                    let app = launch::install(&paths, &cfg, &file, None, &opts(vec![], false, false))?;
                    winbridge::desktop::notify("Installed", &format!("{} is in your application menu", app.name), false);
                    Ok(0)
                } else {
                    cmd_run(&paths, &cfg, Some(file.clone()), None, None, opts(vec![], false, false))
                }
            })();
            if let Err(e) = &result {
                winbridge::desktop::notify(&format!("Could not open {}", file.file_name().unwrap_or_default().to_string_lossy()), &e.to_string(), true);
            }
            return result;
        }
        Cmd::Install { file, name, verbose, args } => {
            let app = launch::install(&paths, &cfg, &file, name.as_deref(), &opts(args, verbose, false))?;
            println!("{} ({})\n  program: {}\n  run:     winbridge run --app {}", app.name, app.id, app.exe.display(), app.id);
        }
        Cmd::Inspect { file, json } => cmd_inspect(&paths, &cfg, &file, json)?,
        Cmd::Ps { json } => {
            let db = AppDb::load(&paths)?;
            let now = winbridge::util::now();
            let rows: Vec<serde_json::Value> = db
                .apps
                .iter()
                .filter_map(|a| launch::running(&paths, &a.id).map(|r| (a, r)))
                .map(|(a, r)| {
                    let (procs, pss) = launch::prefix_usage(&r.wineprefix);
                    serde_json::json!({
                        "id": a.id, "name": a.name, "pid": r.pid, "runtime": r.runtime, "confined": r.confined,
                        "uptime_s": now.saturating_sub(r.started), "processes": procs, "memory_kb": pss,
                        "wineprefix": r.wineprefix,
                    })
                })
                .collect();
            if json {
                print_json(&rows)?;
            } else if rows.is_empty() {
                println!("no application is running");
            } else {
                println!("{:<30} {:>8} {:>9} {:>6} {:>9}  RUNTIME", "APP", "PID", "UPTIME", "PROCS", "MEMORY");
                for r in &rows {
                    let up = r["uptime_s"].as_u64().unwrap_or(0);
                    println!(
                        "{:<30} {:>8} {:>9} {:>6} {:>6} MB  {}{}",
                        r["id"].as_str().unwrap_or(""),
                        r["pid"].as_u64().unwrap_or(0),
                        format!("{}:{:02}:{:02}", up / 3600, up / 60 % 60, up % 60),
                        r["processes"].as_u64().unwrap_or(0),
                        r["memory_kb"].as_u64().unwrap_or(0).div_ceil(1024),
                        r["runtime"].as_str().unwrap_or(""),
                        if r["confined"].as_bool() == Some(true) { " (bwrap)" } else { "" },
                    );
                }
                println!("MEMORY: proportional set size of every process in the prefix (shared libraries counted once)");
            }
        }
        Cmd::List { json } => {
            let db = AppDb::load(&paths)?;
            if json {
                let v: Vec<serde_json::Value> = db
                    .apps
                    .iter()
                    .map(|a| {
                        let mut v = serde_json::to_value(a).unwrap_or_default();
                        let run = launch::running(&paths, &a.id);
                        v["running"] = serde_json::json!(run.is_some());
                        if let Some(r) = run {
                            let (procs, pss) = launch::prefix_usage(&r.wineprefix);
                            v["processes"] = serde_json::json!(procs);
                            v["memory_kb"] = serde_json::json!(pss);
                        }
                        v["shared_with"] = serde_json::json!(db.sharing_prefix(a).map(|o| &o.id).collect::<Vec<_>>());
                        v
                    })
                    .collect();
                print_json(&v)?;
            } else if db.apps.is_empty() {
                println!("no applications yet: `winbridge run program.exe` or `winbridge install setup.exe`");
            } else {
                for a in &db.apps {
                    let last = a.last_run.map(iso_time).unwrap_or_else(|| "never".into());
                    let kind = if a.kind == AppKind::Installer { " [installer]" } else { "" };
                    let kind = if launch::running(&paths, &a.id).is_some() { format!("{kind} [running]") } else { kind.to_string() };
                    println!("{:<30} {:<24} {:<7} last run {last}{kind}", a.id, a.name, a.arch);
                    println!("    {}", a.exe.display());
                }
            }
        }
        Cmd::Runtimes { json, remove, gc, yes } => {
            let rts = runtime::discover(&paths);
            if let Some(id) = remove {
                let rt = rts.iter().find(|r| r.id == id).ok_or_else(|| format!("no runtime '{id}'"))?;
                let size = human_size(winbridge::util::dir_size(&rt.root));
                if !yes && !confirm(&format!("Delete {} ({size}) at {}?", rt.id, rt.root.display())) {
                    return bail("cancelled");
                }
                runtime::remove(&paths, &cfg, rt)?;
                println!("removed {id}");
                return Ok(0);
            }
            if gc {
                let used = runtime::referenced(&paths, &cfg);
                let unused: Vec<&runtime::Runtime> = rts.iter().filter(|r| r.source == "winbridge" && !used.contains_key(&r.id)).collect();
                if unused.is_empty() {
                    println!("nothing to clean up");
                    return Ok(0);
                }
                for r in &unused {
                    println!("unused: {} ({}) {}", r.id, human_size(winbridge::util::dir_size(&r.root)), r.root.display());
                }
                if !yes && !confirm("Delete these runtimes?") {
                    return bail("cancelled");
                }
                for r in unused {
                    runtime::remove(&paths, &cfg, r)?;
                    println!("removed {}", r.id);
                }
                return Ok(0);
            }
            if json {
                print_json(&rts)?;
            } else if rts.is_empty() {
                println!("no runtimes found");
            } else {
                for r in rts {
                    let d = if cfg.default_runtime.as_deref() == Some(&r.id) { " (default)" } else { "" };
                    println!("{:<24} {:<7} {:<18} {:<10} {}{d}", r.id, format!("{:?}", r.kind).to_lowercase(), r.version, r.arches.join("+"), r.root.display());
                }
            }
        }
        Cmd::Update { proton_ge, tag, list_wine, wine } => {
            if list_wine {
                for v in update::wine_archive_versions()? {
                    println!("{v}");
                }
            } else if let Some(v) = wine {
                let dest = update::install_wine(&paths, &v)?;
                let rt = runtime::discover(&paths).into_iter().find(|r| r.root == dest);
                match rt {
                    Some(r) => println!("installed {} ({} {}); pin it with `winbridge configure <app> --runtime {}`", dest.display(), r.id, r.version, r.id),
                    None => println!("installed {} but it was not detected as a runtime; check `winbridge doctor`", dest.display()),
                }
            } else if proton_ge {
                let dest = update::install_ge(&paths, tag.as_deref())?;
                println!("installed {}", dest.display());
            } else {
                match update::pending_system_updates() {
                    Ok(u) if u.is_empty() => println!("runtime and kernel packages are up to date"),
                    Ok(u) => {
                        println!("pending package updates (install with `sudo pacman -Syu`):");
                        u.iter().for_each(|l| println!("  {l}"));
                    }
                    Err(e) => eprintln!("package check: {e}"),
                }
                match update::ge_release(None) {
                    Ok(r) => {
                        let have = runtime::discover(&paths).iter().any(|x| x.root.ends_with(&r.tag_name));
                        println!("GE-Proton latest: {}{}", r.tag_name, if have { " (installed)" } else { " (install: winbridge update --proton-ge)" });
                    }
                    Err(e) => eprintln!("GE-Proton check: {e}"),
                }
            }
        }
        Cmd::Configure(a) => cmd_configure(&paths, *a)?,
        Cmd::Redist { cmd } => match cmd {
            RedistCmd::List => {
                for r in winbridge::redist::CATALOG.iter() {
                    println!("{:<10} {}\n           {}", r.id, r.description, r.url);
                }
                println!("{:<10} {}\n           https://dl.winehq.org/wine/wine-mono/", winbridge::redist::MONO_ID, winbridge::redist::MONO_DESCRIPTION);
            }
            RedistCmd::Install { app, ids } => {
                let a = AppDb::load(&paths)?.find(&app)?.clone();
                for id in &ids {
                    winbridge::redist::find(id)?;
                }
                let mut failed = false;
                for id in ids {
                    let code = winbridge::redist::install(&paths, &cfg, &a, &id)?;
                    let (ok, meaning) = winbridge::redist::describe_exit(code);
                    println!("{id}: exit code {code}: {meaning}");
                    failed |= !ok;
                }
                if failed {
                    return Ok(1);
                }
            }
        },
        Cmd::Profiles { cmd } => match cmd {
            ProfileCmd::List { json } => {
                let all = winbridge::config::load_profiles(&paths)?;
                if json {
                    let v: Vec<_> = all.iter().map(|(f, p)| serde_json::json!({"file": f, "profile": p})).collect();
                    print_json(&v)?;
                } else if all.is_empty() {
                    println!("no profiles in {}", paths.profiles_dir().display());
                } else {
                    for (f, p) in all {
                        let m = p.exe_name.clone().or(p.sha256.clone()).unwrap_or_default();
                        println!("{:<32} matches {:<24} {}", p.name, m, f.display());
                    }
                }
            }
            ProfileCmd::Add { file, force } => {
                for f in winbridge::profiles::add(&paths, &file, force)? {
                    println!("added {}", f.display());
                }
            }
            ProfileCmd::Bundle { files, output } => {
                let n = winbridge::profiles::bundle(&files, &output)?;
                println!("{n} profile(s) written to {}", output.display());
            }
            ProfileCmd::Remove { name } => println!("removed {}", winbridge::profiles::remove(&paths, &name)?.display()),
            ProfileCmd::Match { file } => {
                let hits = winbridge::profiles::matching(&paths, &launch::absolute(&file)?)?;
                if hits.is_empty() {
                    println!("no profile applies");
                }
                for (f, p) in hits {
                    println!("{}  ({})\n  {}", p.name, f.display(), serde_json::to_string(&p.settings)?);
                }
            }
            ProfileCmd::Import { url, sha256, sig, keyring, force } => {
                let trust = match (&sha256, &sig, &keyring) {
                    (Some(h), _, _) => winbridge::profiles::Trust::Sha256(h),
                    (None, Some(s), Some(k)) => winbridge::profiles::Trust::Signature { sig_url: s, keyring: k },
                    _ => return bail("refusing an unverified import: give --sha256 HASH, or --sig URL --keyring FILE"),
                };
                for f in winbridge::profiles::import(&paths, &url, trust, force)? {
                    println!("imported {}", f.display());
                }
            }
        },
        Cmd::Logs { app, lines, json } => cmd_logs(&paths, app, lines, json)?,
        Cmd::Doctor { json } => {
            let checks = system::doctor(&paths);
            if json {
                print_json(&checks)?;
            } else {
                for c in &checks {
                    println!("[{:<4}] {:<16} {}", c.level, c.name, c.detail);
                }
            }
            if checks.iter().any(|c| c.level == "fail") {
                return Ok(1);
            }
        }
        Cmd::Stop { app } => {
            let a = AppDb::load(&paths)?.find(&app)?.clone();
            if launch::stop(&paths, &a.id)? {
                println!("stopped {}", a.id);
            } else {
                println!("{} is not running", a.id);
            }
        }
        Cmd::Remove { app, keep_prefix, purge_logs, yes } => {
            if launch::running(&paths, &AppDb::load(&paths)?.find(&app)?.id).is_some() {
                return bail("the application is running; `winbridge stop` it first");
            }
            let db = AppDb::load(&paths)?;
            let a = db.find(&app)?.clone();
            let size = human_size(winbridge::util::dir_size(&a.prefix));
            // launch::remove keeps a prefix other apps use; say so instead of announcing a deletion.
            let shared: Vec<&str> = db.sharing_prefix(&a).map(|o| o.id.as_str()).collect();
            let what = if keep_prefix {
                "unregister".to_string()
            } else if !shared.is_empty() {
                format!("unregister (prefix {} is kept: shared with {})", a.prefix.display(), shared.join(", "))
            } else {
                format!("delete {} ({size}), including everything installed in it", a.prefix.display())
            };
            if !yes && !confirm(&format!("Remove '{}': {what}?", a.name)) {
                return bail("cancelled (use --yes in scripts)");
            }
            launch::remove(&paths, &a, keep_prefix, purge_logs)?;
            println!("removed {}", a.id);
        }
        Cmd::Backup { verify, list, json } => {
            if list && json {
                let v: Vec<_> = system::backups()
                    .into_iter()
                    .map(|b| serde_json::json!({"path": b, "size": winbridge::util::dir_size(&b)}))
                    .collect();
                print_json(&v)?;
            } else if list {
                for b in system::backups() {
                    println!("{}  {}", b.display(), human_size(winbridge::util::dir_size(&b)));
                }
            } else if let Some(v) = verify {
                let dir = if v.is_empty() { latest_backup()? } else { PathBuf::from(v) };
                let (n, bad) = system::verify(&dir)?;
                if bad.is_empty() {
                    println!("{}: {n} files verified OK", dir.display());
                } else {
                    for b in &bad {
                        eprintln!("  {b}");
                    }
                    return bail(format!("{}: {} of {n} files failed verification{}", dir.display(), bad.len(), if winbridge::util::is_root() { "" } else { " (run with sudo: some files are root-only)" }));
                }
            } else {
                let dir = system::backup_create()?;
                println!("backup created: {}", dir.display());
            }
        }
        Cmd::Restore { dir, scope, apply } => {
            let dir = match dir {
                Some(d) => d,
                None => latest_backup()?,
            };
            let steps = system::restore_plan(&dir, &scope)?;
            println!("restore from {} (scope: {scope}):", dir.display());
            for s in &steps {
                println!("  {} -> {}", s.from.display(), s.to.display());
            }
            if !apply {
                println!("dry run. Re-run with --apply (as root) to restore; current files are saved first");
            } else if confirm("Overwrite these system files?") {
                let aside = system::restore_apply(&dir, &steps)?;
                println!("restored. Previous files saved in {}", aside.display());
            } else {
                return bail("cancelled");
            }
        }
        Cmd::Recovery { path } => {
            let (text, specific) = system::recovery_guide();
            if specific {
                println!("guide:   {}", system::MACHINE_GUIDE);
            } else {
                println!("guide:   generic template (no {} yet: copy this text there and fill in the placeholders)", system::MACHINE_GUIDE);
            }
            for b in system::backups() {
                println!("backup:  {} (copy of the guide inside: RECOVERY.md)", b.display());
            }
            if !path {
                println!();
                print!("{text}");
            }
        }
        Cmd::Integrate { enable, disable, desktop, hyprland, json } => {
            // Validate before --enable/--disable change anything.
            let desktop = desktop.as_deref().map(on_off).transpose()?;
            let hyprland = hyprland.as_deref().map(on_off).transpose()?;
            if enable {
                system::integrate_enable()?;
            } else if disable {
                system::integrate_disable()?;
            }
            match desktop {
                Some(true) => winbridge::desktop::enable()?,
                Some(false) => winbridge::desktop::disable()?,
                None => {}
            }
            match hyprland {
                Some(true) => winbridge::desktop::hyprland_enable()?,
                Some(false) => winbridge::desktop::hyprland_disable()?,
                None => {}
            }
            let hypr = winbridge::desktop::hyprland_status();
            let s = system::integration_status();
            let d = winbridge::desktop::status();
            if json {
                return print_json(&serde_json::json!({
                    "binfmt_registered": s.registered, "binfmt_persistent": s.persistent,
                    "wine_rule_masked": s.wine_masked, "handler_installed": s.handler_present,
                    "rule": system::binfmt_rule(), "desktop_file": d.desktop_file, "mime_defaults": d.defaults,
                    "hyprland_rule": hypr,
                    "running_kernel": std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim(),
                    "kernels": system::installed_kernels(),
                })).map(|_| 0);
            }
            println!("desktop double-click:    {}", d.desktop_file);
            for (t, h) in &d.defaults {
                println!("  {t:<46} {}", if h.is_empty() { "(none)" } else { h });
            }
            println!("hyprland window rule:    {hypr} ({})", winbridge::desktop::hypr_dir().join(winbridge::desktop::HYPR_FILE).display());
            println!("binfmt rule registered:  {}", s.registered);
            println!("persistent (boot):       {} ({})", s.persistent, system::BINFMT_CONF);
            println!("Wine DOSWin rule masked: {} ({})", s.wine_masked, system::WINE_MASK);
            println!("handler installed:       {} ({})", s.handler_present, system::HANDLER);
            println!("rule:                    {}", system::binfmt_rule());
        }
        Cmd::Kmod { cmd } => cmd_kmod(cmd)?,
    }
    Ok(0)
}

fn main() -> ExitCode {
    // Rust ignores SIGPIPE, which makes println! panic in `winbridge list | head`.
    // Restore the default so a closed pipe ends the process quietly, like other CLI tools.
    // SAFETY: called once at startup, before any threads exist.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    match real_main() {
        Ok(code) => ExitCode::from(u8::try_from(code.clamp(0, 255)).unwrap_or(1)),
        Err(e) => {
            eprintln!("winbridge: {e}");
            ExitCode::from(1)
        }
    }
}
