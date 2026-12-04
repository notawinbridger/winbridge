# Architecture

```
 ./app.exe ──execve──▶ [winbridge_binfmt module, optional: PE exe/dll, .msi] ─┐
                      └▶ kernel binfmt_misc ──(magic "MZ", fallback)──────────┴▶ /usr/local/bin/winbridge-exec app.exe args
                                                              │
 winbridge run/install/... (CLI, GUI later) ─────────────────▶│
                                                              ▼
                          ┌──────────────── winbridge (Rust library) ────────────────┐
                          │ analyze  ── winbridge-pe (PE parser, no unsafe, fuzzed)   │
                          │ runtime  ── discover Wine/Proton, select per program       │
                          │ config   ── settings, profiles, app database (JSON)        │
                          │ prefix   ── create prefix, sandbox, drive mapping          │
                          │ launch   ── env, spawn, supervise, logs, history, install  │
                          │ system   ── doctor, backup/restore, binfmt integration     │
                          │ kmod     ── optional kernel module: status, DKMS plans     │
                          │ update   ── package check, verified GE-Proton download     │
                          └───────────────────────────────────────────────────────────┘
                                                              │
                                                              ▼
                                         wine / proton  ──▶ Windows program
```

## Design decisions

**Kernel does recognition only.** binfmt_misc matches `MZ` and hands the file
to `winbridge-exec`. All compatibility logic stays in user space. The optional
module `winbridge_binfmt` (`kmod/`, installed with `winbridge kmod install`)
does the same job with exact PE/MSI recognition. It sits ahead of binfmt_misc
in the kernel's handler list and declines everything else, so binfmt_misc
remains the fallback. See [docs/kernel-integration.md](docs/kernel-integration.md).

**System changes are plans.** `kmod install/remove` (like `restore`) build a
list of steps from the current state with a pure function (`kmod::install_plan`,
unit-tested), print it, and execute it only with `--apply` as root. Execution
stops at the first failure and prints what was done.

**ELF is never touched.** The rule matches the `MZ` magic only; ELF and
scripts are handled by `binfmt_elf`/`binfmt_script` before binfmt_misc
is consulted.

**The handler validates.** `MZ` also matches 16-bit DOS programs and random
files. The handler parses the PE header and refuses DLLs, drivers, EFI
images and DOS programs with a clear message and exit code 126. It hands
`.msi` packages to the installer path (`launch::exec_action`).

**No daemon yet.** Every command is a short-lived process that reads and
writes JSON files atomically (temp file + rename). A persistent service adds
failure modes and buys nothing until there is a GUI that needs live events.
The GUI will call the CLI with `--json` first; a D-Bus user service follows only
if that proves too slow (ROADMAP).

**One prefix per application.** This gives isolation, so one app's DLL
overrides and redistributables cannot break another. The cost is disk space:
a fresh prefix measured 380 MiB with Wine 11.23. Reducing that is on the
ROADMAP (milestone 3).

**Runtime selection** (`runtime::select`): app setting > global default >
automatic. Automatic means: Direct3D programs (importing `d3d8/9/10/11/12` or `dxgi`)
use the newest Proton if one is installed and `prefer_proton_for_games` is on.
Installers always use Wine. Otherwise system Wine, then the newest runtime
that supports the program's architecture. The reason is logged.

**Settings layering**: matching compatibility profiles (by file name or
SHA-256), then the app's own settings. `WINEDLLOVERRIDES` values are
validated so a profile cannot inject extra overrides or env syntax.

**Wine's menu builder is disabled** (`winemenubuilder.exe=`). WinBridge owns
the desktop integration, so Wine does not scatter `.desktop` files and MIME
associations that bypass WinBridge.

## PE analyzer (`crates/winbridge-pe`)

Reads through a `Source` trait (`pread` on files), so multi-GB installers are
never loaded whole. Every offset is checked against the file size and every
loop is capped (96 sections, 4096 import descriptors, 256-byte names). A
test truncates and corrupts a synthetic image at every position to make sure
it never panics. Installer detection scans the first 4 MiB and the overlay head.

## Process supervision

- Console programs keep the terminal (stdin/stdout). stderr is copied to the
  log and echoed.
- GUI programs' output only goes to the log (`--verbose` echoes it).
- After the main process exits, WinBridge waits for the prefix's other
  processes (`wineserver -w`), because many launchers exit right after
  starting the real program. `--no-wait` turns this off.
- The program's exit code becomes WinBridge's exit code (signal N gives 128+N),
  so `./app.exe; echo $?` behaves like a native program.

## Concurrency and run tracking

- `apps.json` is only changed through `AppDb::update`, which holds an
  exclusive `flock` on `apps.lock` across load, modify and save.
- Each live run writes `<state>/running/<app>.json` with a PID (WinBridge's
  own for unconfined runs, so `stop` and signals reach it while it waits for
  `wineserver -w`; bwrap's for confined runs) and the
  process start time (`/proc/<pid>/stat` field 22), and removes it when the
  run ends. Liveness compares the start time, because Wine rewrites its
  command line to the Windows path, and the start time also rules out reused
  PIDs.
- `stop` kills the bwrap process for confined runs (its PID namespace then
  dies with it) or runs `wineserver -k` on the prefix for unconfined runs.

## Signals

During a run, SIGTERM, SIGINT and SIGHUP are blocked in WinBridge and taken by
a `sigwait` thread, so no code runs inside a signal handler. The program's own
process gets an empty mask (set in `pre_exec`, because `Command` passes the
parent's mask on). SIGTERM and SIGHUP stop the run the same way `winbridge stop`
does. SIGINT does the same only for confined runs; unconfined programs are in
the terminal's process group and receive Ctrl-C themselves. After the run, a
signal makes WinBridge exit with 128+N.

## Isolation (`sandbox.rs`)

With `isolation = "bwrap"`, the runtime command is wrapped as
`bwrap … -- /bin/sh -c '"$0" "$@"; rc=$?; "$WB_WINESERVER" -w; exit $rc' wine W:\app.exe …`.
The wait runs inside the sandbox, because the sandbox has its own `/tmp`,
and therefore its own wineserver. Prefix creation (`wineboot`) runs unconfined
beforehand: it is Wine's own code, not the program's.

## Runtime provisioning

- WinBridge-managed runtimes live in `~/.local/share/winbridge/runtimes/<name>`.
  A directory containing `proton` is a Proton build; one containing `bin/wine` is a Wine build.
- Arch archive packages are unpacked (`usr/` only) and moved into place. Wine
  is relocatable: the process runs from the unpacked tree, which was verified
  by checking `/proc/<pid>/exe` during a run.
- Runtime IDs are derived from the version (`wine-11-22`). Pinning is the app setting `runtime`.
- `runtime::referenced` collects the users of each runtime (apps, the global
  default, live runs). Removal refuses any runtime that has a user, or that
  WinBridge did not install.

## GUI (`gui/`)

The GUI is a thin Qt 6/QML client. Its C++ `Backend` singleton runs `winbridge`
with `--json` through `QProcess` and hands the result to a JavaScript callback.
Running applications are started detached, so they outlive the GUI. It contains
no backend logic, so the GUI and the CLI cannot drift apart. The executable is
found through `$WINBRIDGE_BIN`, then `/usr/local/bin/winbridge`, then `$PATH`.

## Desktop integration

- `winbridge-open.desktop` (hidden) handles the `.exe`/`.msi` MIME types and runs `winbridge open %f`.
- Per-app entries `winbridge-<id>.desktop` use the icon extracted from the program.
  `StartupWMClass` is the lowercased executable name, which is what Wine sets
  as the window class.

## Sandbox

See [docs/security.md](docs/security.md).
