# Changelog

## 0.10.0

### Added
- `winbridge ps [--json]`: running apps with PID, uptime, the number of processes in their prefix
  and their memory (summed PSS, so shared libraries count once; sandboxed programs included). `list
  --json` has `processes` and `memory_kb` for running apps, and the GUI shows the memory next to
  "running" without rebuilding the list on every poll.
- docs/compatibility.md: Direct3D and .NET results (KeePass 2.62 on Wine Mono, Godot 4.7.2,
  PPSSPP 1.20.4) on Wine 11.23 and GE-Proton11-14, all confined with the network off.

### Changed
- `redist install <app> mono` is now tested end to end (KeePass 2.62).
- DKMS package `winbridge-binfmt` 0.10.0 (no module changes).

## 0.9.0

### Added
- `winbridge redist install <app> mono`: Wine Mono for .NET Framework programs. The version and
  SHA-256 come from the `appwiz.cpl` of the app's Wine runtime (the values Wine checks its own Mono
  download against); the download from dl.winehq.org must match, and is kept in Wine's cache
  (`~/.cache/wine`), where Wine also finds it for other prefixes. Proton runtimes are refused (they
  bring their own). Unit-tested; not yet run end to end. `inspect` and `doctor` point to it for .NET
  programs.

### Changed
- GUI: about half the memory. It uses Qt Quick's software renderer (no GL driver and no GPU
  buffers: 71 to 37 MB PSS measured; `QT_QUICK_BACKEND` or `QSG_RHI_BACKEND` still pick another
  one), and pages are built the first time they are opened instead of all at start-up (79 to 71 MB
  PSS before the renderer change; the start-up also no longer runs six CLI commands).
- DKMS package `winbridge-binfmt` 0.9.0 (no module changes).

### Fixed
- `integrate --desktop` together with `--enable`/`--disable` could half-apply (one needs root, the
  other refuses it); it is now refused up front. `--desktop off` refuses sudo like `on`.
- A failed Wine Mono download no longer leaves a `.part` file in Wine's cache.

## 0.8.0

### Added
- Windows 11 look, on by default (`configure --global --theme windows11|wine`; GUI: Global settings >
  Look of Windows programs). On its next run each Wine prefix gets Windows 11 colours (light surfaces,
  accent `#0067C0`), Wine's flat `aero` theme when the prefix has it (flat menus and controls), and a
  host font for Segoe UI and dialogs (`MS Shell Dlg`): Segoe UI, Selawik, Inter, Noto Sans or Open
  Sans, whichever is installed. It is applied with `regedit` from outside the prefix, once per look
  revision and Wine version (`pfx/.winbridge-theme`), and a failure never stops the program.
  Sandboxed (`--isolation bwrap`) prefixes get it only in the run that creates them: host-side Wine
  must not run in a prefix a sandboxed program wrote to. Proton prefixes are left alone; `wine` does
  not undo the look in prefixes that already have it.
- `integrate --hyprland on|off` (Hyprland Lua config): a window rule that centers floating Windows
  program windows (Wine places dialogs and fixed-size windows in the top-left corner). It writes
  `~/.config/hypr/winbridge.lua` and one `require` line in `user.lua` when `hyprland.lua` loads it
  (DarkShadow's Shell), else in `hyprland.lua`; links to dotfile repositories are kept.
  `integrate` shows its state (`hyprland_rule` in `--json`). It refuses sudo and cannot be combined
  with `--enable`/`--disable`.

### Changed
- DKMS package `winbridge-binfmt` 0.8.0 (no module changes); `install.sh` builds it before removing 0.7.x.
- `winbridge add` writes a menu entry (before, only `install` did). A program that is only run gets a
  hidden entry (`NoDisplay=true`), so docks and task lists such as DarkShadow's Shell's show its name
  and icon; `configure` keeps an entry hidden or shown.
- Menu entry icons are the program's largest icon image, saved as PNG when the program has one (most
  do), else as a one-image `.ico`. Before, the whole `.ico` was saved, and Qt and most docks drew its
  first image, often the 16-pixel one. Existing entries get it at the next `add` or `configure`.
  Entries and icons are written to a temporary file and renamed, so a shell never reads half a file.
- Files WinBridge rewrites (`mimeapps.list`, Hyprland config) keep their permissions.

### Fixed
- A sandboxed program could delete its prefix's `system.reg`; the next sandboxed run then ran
  `wineboot` outside the sandbox in that folder, where Wine would load the program's planted DLLs.
  A sandboxed run now refuses a prefix folder without `system.reg`.

## 0.7.1

### Changed
- `install.sh` replaces `kmod/winbridge-kmod-installer.sh`: one POSIX shell installer for any
  distribution (install/uninstall/status). It clones the repository as the invoking user and builds
  WinBridge and the kernel module from that clone, so only `install.sh` needs to be shared. It uses
  DKMS when present, or else a one-off build for the running kernel. Checked by `make -C kmod test`.
- DKMS package `winbridge-binfmt` 0.7.1; its sources go to `/usr/src/winbridge-binfmt-0.7.1/`. An
  `install.sh` upgrade from 0.7.0 builds 0.7.1 first and then removes 0.7.0.

### Fixed
- `restore --apply` copied files that `SHA256SUMS` did not list (an empty `SHA256SUMS` verified "0
  files" and passed); it now refuses them, and refuses backup directories not owned by root or
  writable by group/others.
- `restore --apply` overwrote kernels and module trees in place and interleaved saving with
  restoring, so a full disk or an interruption could leave a half-written kernel. All current files
  are now saved first; then everything is copied alongside its target (a failed copy changes
  nothing), flushed to disk, and renamed into place. A directory is renamed aside before the new
  one takes its place, instead of being deleted first.
- `restore --scope efi` found nothing when the EFI system partition is mounted at `/boot`, and never
  restored systemd-boot's `loader/`. A restore with nothing to copy now fails instead of printing
  "restored".
- The "latest" backup (`restore`, `backup --verify`, `kmod install --apply`) was the last by name, not
  by time, for two backups made on the same day.
- `integrate --enable` accepted `/etc/binfmt.d/wine.conf` as a symlink to anything, not only
  `/dev/null`, so Wine's rule won again after a reboot. It also unregistered Wine's rule before
  registering WinBridge's, so a failed registration left no handler.
- `integrate --enable --desktop <bad value>` changed binfmt_misc before rejecting the value.
- A broken `config.json` made every command fail, including `doctor`, `backup`, `restore` and
  `recovery`; `doctor` now reports it (and a broken `apps.json`) as a failed check.
- An unknown `isolation` value in `config.json` (e.g. `Bwrap`) silently ran programs unconfined; it is
  now an error.
- `doctor` reported a kernel backup as OK when none was of the running kernel (which
  `kmod install --apply` requires).
- `kmod install|remove --apply` said "Nothing was changed" when the first command failed part-way;
  a failed removal suggested running the removal again as the undo.
- `configure` silently ignored per-app options with `--global` and global options with an app;
  `--wine-debug -all` was rejected as an unknown option; `backup --json` without `--list` created a
  backup.
- A relative `WINBRIDGE_HOME` was stored as relative prefix paths in `apps.json`.
- `remove` asked to confirm deleting the prefix when another application shares it, although the
  shared prefix is kept.
- On systems where `/home` is a symlink (Fedora Atomic), a program saved directly in `~` could
  still expose all of home to the sandbox: the check compared the resolved program folder with the
  unresolved `$HOME`.
- A refused second run on a shared prefix had already changed it (drive mappings, `wineboot`); the
  check now comes first, and a lock on the prefix closes the window between two launches started
  together. `configure --winecfg` respects it, too.
- A symlinked `pfx/dosdevices`, or a symlinked `pfx` before the prefix was created, aimed host-side
  changes outside the prefix.
- An invalid `isolation` in `config.json` could not be fixed with `configure --global`.
- `integrate --enable` wrote the boot-time rule and Wine mask before registering; a failed
  registration left Wine's rule masked at the next boot.
- Kernel module: an exec whose path the interpreter cannot open (`execveat` with `O_CLOEXEC`) is
  now refused before a runner is opened, as binfmt_misc does.
- `install.sh`: an upgrade builds the new module before removing the old one, so a kernel that cannot
  build it keeps a working module; a failed `dkms remove` no longer deletes that version's sources
  (which left dkms unable to remove it ever); root builds and installs the module from its own copy
  of the sources, taken right after the clone, and refuses symlinks there; runner paths found on
  `PATH` that the module would refuse are left out of its options.
- GUI: `tst_gui` refuses to run without a throwaway `WINBRIDGE_HOME`; `tests/run.sh` prints its usage
  when the CLI was not built.

## 0.7.0

### Added
- Optional kernel module `winbridge_binfmt` (`kmod/`, DKMS package `winbridge-binfmt` 0.7.0).
  It recognises PE executables, DLLs and `.msi` packages at execve, and runs
  `winbridge-exec <program> <args>`. The binfmt_misc rule stays registered as the fallback.
- `winbridge kmod status [--json]`: whether the module is loaded, its `interpreter` parameter,
  DKMS state per kernel (parsed from `dkms status`), headers per kernel, the autoload file, taint
  flags (O/E explained), lockdown, `sig_enforce`, Secure Boot, and the fallback rule.
- `winbridge kmod install|remove [--apply]`: dry run by default (prints every command and file).
  `install --apply` needs root, a verified backup of the running kernel, lockdown `[none]` and
  `sig_enforce` off. It then writes the sources to `/usr/src/winbridge-binfmt-0.7.0/`, runs
  `dkms add` and `dkms install` for each kernel with headers, writes
  `/etc/modules-load.d/winbridge.conf` and runs `modprobe`. It stops at the first failure and
  prints the undo command. `remove --apply` can be run again safely.
- `kmod/winbridge-kmod-installer.sh`: a self-contained POSIX shell installer for any distribution
  (install/uninstall/status), with the module sources embedded. It uses DKMS when present, or
  else a one-off build for the running kernel. It offers the headers package command for
  Arch, Debian/Ubuntu, Fedora, RHEL-likes, openSUSE, Alpine and Void. It is generated by
  `make -C kmod installer` and checked by `make -C kmod test`. Neither WinBridge nor Wine is
  required to install; it offers to install Wine when both are missing.
- The module falls back to plain Wine when WinBridge is not installed (parameter `wine`, a search
  list): `wine <program>`, `wine msiexec /i <package.msi>`; DLLs are declined there. With no
  runner at all it returns `ENOEXEC` without touching the exec.
- `doctor`: a "kernel module" check (info; warns if the module is loaded but an installed kernel with
  headers has no DKMS build).
- RECOVERY.md section 5: unload and remove the module with or without WinBridge, and boot with
  `module_blacklist=winbridge_binfmt`.

### Changed
- `winbridge-exec` with a DLL, DOS program, driver/EFI image or non-Windows file prints a clear
  message and exits with 126 ("cannot execute") instead of 1. The DLL message points to
  `winbridge inspect`.
- `winbridge-exec` with a `.msi` package (reachable through the kernel module) now uses the
  installer path (`winbridge install`): the installed program is registered and gets a menu entry.
  Before, the package was registered as an application.
- Version numbers in `Cargo.toml` follow the release (0.7.0; they were still 0.1.0).
- Standalone installer: installs WinBridge itself from its git repository (built as the sudo/doas
  user, never root; `--no-winbridge`, `--repo`, `--ref`, `--prefix`, `--reinstall`); files listed in
  `/var/lib/winbridge-installer/installed-files` and removed by `uninstall`. Linux Mint and LMDE are
  supported distributions. Package commands run non-interactively after one confirmation, with the
  terminal as input. Rust is offered from the distribution where it is new enough; on
  Debian/Ubuntu/Mint the installer shows the rustup command instead of running it.
- Kernel module: falls back to plain Wine when WinBridge is absent (see Added); `KDIR` defaults to
  `/lib/modules/<release>/build`; `LLVM=1` is added for clang-built kernels.
- bubblewrap isolation passes only an allowlist of host environment variables (locale, display,
  audio, Wine/Proton/DXVK, GPU drivers) plus per-app settings.
- GUI: System page shows the kernel module state; Logs page uses a short date and refreshes when
  opened; global settings revert when the CLI refuses a change.

### Fixed
- Kernel module: a runner that exists but cannot be executed (no exec bit, `noexec` mount) made every
  PE exec fail with `EACCES`; runners are now opened before the exec is changed and skipped if they
  fail, and builds on kernels before 6.14 use `allow_write_access`.
- Ctrl-C/SIGTERM during the second program of one command (`redist install app vcrun-x64 vcrun-x86`)
  killed WinBridge instead of the program; one signal thread now serves every run.
- `winbridge stop` and SIGTERM did nothing while WinBridge waited on `wineserver -w` (unconfined runs).
- `--no-wait` still waited for every process in the prefix.
- Two runs started in the same second overwrote the first run's log.
- bubblewrap: an X11 cookie in `$XDG_RUNTIME_DIR` was hidden by the tmpfs, so X11 login failed.
- bubblewrap: the whole host environment (tokens, API keys) reached the confined program.
- Signed profile import wrote through a predictable `/tmp` directory (symlink attack by another local
  user); it now uses the user's cache directory.
- Profile import silently dropped profiles whose names map to the same file name.
- A hostile GE-Proton release tag from the GitHub API could place files outside WinBridge's
  directories.
- `inspect` hung on a FIFO named like a DLL; only regular files count as DLLs.
- GUI: names starting with `-` could not be saved; the settings dialog did not fit the minimum window;
  the page list was unreachable with Tab; callback errors were silent; failures reported only on stdout
  showed no message; the Applications list was rebuilt every 4 s; runtime actions could run twice;
  the Logs outcome column was pushed off-screen; 17 controls had no accessible name.

## 0.6.0 (unreleased)

### Added
- `winbridge redist list|install`: Visual C++ v14 runtime (x64, x86) from Microsoft's documented
  permalinks, Authenticode-verified with `osslsigncode` against pinned Microsoft roots
  (`data/certs/microsoft-roots.pem`); final host must be `*.microsoft.com`; signer must be
  Microsoft Corporation. GUI: button in the app settings dialog.
- Reflink prefix templates: on btrfs/XFS, new Wine prefixes are copy-on-write clones of a
  per-runtime template (automatic; ext4 falls back to `wineboot` and records `.no-reflink`).
- `winbridge profiles bundle`, `scripts/sign-profiles.sh`, `profiles/` for publishing signed collections.

- `redist install` interprets Windows Installer exit codes (0/1641/3010 success, 1638 already
  installed, 1602/1603/1618 failure; source: learn.microsoft.com/windows/win32/msi/error-codes)
  and exits non-zero on failure.
- docs/compatibility.md: PuTTY 0.85, 7-Zip 26.06 and Notepad++ 8.9.9.1 tested confined with
  network off; all work with default settings.

### System changes (approved)
- Installed `osslsigncode` 2.16 (AUR, built locally; PKGBUILD reviewed; docs build dropped to avoid pandoc).
- Installed `xfsprogs` (core) to test reflinks on a temporary XFS image (removed after the test).

## 0.5.0

### Added
- Signal forwarding: SIGTERM/SIGHUP to winbridge (SIGINT for confined runs) stop the
  program and are recorded as "stopped by user". Signals are handled on a `sigwait` thread
  (new dependency: `libc`).
- `--controllers on|off|default`: game controllers inside the bwrap sandbox.
- Dependency analysis follows native (non-Wine) DLLs found in the prefix.
- Runtime library check: `doctor` and `update --wine` report missing system libraries
  (using the runtime's own bundled library path, as Proton does at launch).
- `winbridge add <file>`: register a program without starting it.
- GUI test suite (Qt Quick Test) running against the real CLI.

### Fixed
- GE-Proton 11 archives use a `<tag>-x86_64` top folder; the installer now detects the folder.
- A verified cached GE-Proton download is reused instead of downloading it again.

### Tested
- GE-Proton11-14 end to end: prefix creation, exit codes, and runs under bwrap with network off.

## 0.4.0

### Added
- `update --list-wine` / `--wine VERSION`: install Wine from the Arch Linux Archive into
  `~/.local/share/winbridge/runtimes/wine-<ver>`, signature-checked with `gpgv` against
  `/etc/pacman.d/gnupg/pubring.gpg`, rejecting keys in `archlinux-revoked`.
- `runtimes --remove ID`, `runtimes --gc`: delete WinBridge-installed runtimes that no app,
  default or live run uses.
- `profiles list|add|remove|match|import`; import requires `--sha256` or `--sig` + `--keyring`.
- Run history records runs ended by `winbridge stop`.
- GUI: Profiles page; Wine version install, runtime removal and cleanup on the Runtimes page.

## 0.3.0

### Added
- Opt-in bubblewrap isolation per app or globally (`--isolation bwrap`), with
  `--network off`. Waiting for the prefix happens inside the sandbox, because
  its wineserver is private.
- `winbridge stop <app>`; running state in `list` / `list --json` and the GUI (Stop button).
- Shared prefixes (`configure --share-prefix-with`); `remove` keeps a prefix still in use.
- `doctor`: bubblewrap availability, unused prefixes with their size.
- GUI: isolation, network and prefix sharing in the app dialog; global isolation and network settings.

### Fixed
- Concurrent `winbridge` processes could lose each other's `apps.json` changes;
  all writes now hold an exclusive lock.

### Changed
- Minimum Rust version 1.89 (`File::lock`).

## 0.2.0

### Added
- `winbridge-gui`: Qt 6/QML desktop interface using the CLI's JSON output.
- `winbridge open` for file-manager double-click; desktop notifications on errors.
- `winbridge integrate --desktop on|off`: per-user MIME association (edits only
  its own lines in `mimeapps.list` and keeps a backup).
- PE icon extraction (`winbridge_pe::extract_icon`); installed apps get their own icon.
- JSON output for `integrate` and `backup --list`; `install -- <installer args>`.

### System changes (approved)
- GRUB: linux-lts entry added; default pinned to the `linux` entry by ID.
- binfmt_misc: `winbridge` rule registered and persistent; Wine's `DOSWin` masked.

### Security
- Icon extraction caps the total image size (16 MiB) to stop hostile files from
  exhausting memory.

## 0.1.0

### Added
- `winbridge-pe`: PE32/PE32+ parser (arch, subsystem, imports, delay imports,
  .NET, overlay, installer and admin-manifest detection).
- `winbridge` CLI: run, install, inspect, list, runtimes, update, configure,
  logs, doctor, remove, backup, restore, recovery, integrate.
- `winbridge-exec` binfmt_misc entry point.
- Per-application prefixes with sandbox (no `Z:` drive, no `$HOME` symlinks).
- Run history and per-run logs.
- Kernel/boot backup with SHA-256 manifest; restore that saves the current files first.
- RECOVERY.md for this machine.

### Fixed during development
- Installer detection counted Wine's default programs (e.g. wordpad.exe) as installed
  output; the "before" snapshot is now taken after prefix creation.
- `run` as root wrote the app database before refusing; the refusal now comes first.
