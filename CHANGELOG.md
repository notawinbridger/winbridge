# Changelog

## 0.7.0 (unreleased)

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
- `install.sh`: one POSIX shell installer for any distribution (install/uninstall/status). It
  clones the repository as the invoking user and builds WinBridge and the kernel module from
  that clone. It uses DKMS when present, or else a one-off build for the running kernel. It
  offers the headers package command for Arch, Debian/Ubuntu, Linux Mint, Fedora, RHEL-likes,
  openSUSE, Alpine and Void. Checked by `make -C kmod test`. Wine is optional; it offers to
  install it when neither WinBridge nor Wine is present.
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
- `install.sh` installs WinBridge itself from its git repository (built as the sudo/doas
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
