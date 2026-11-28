# Changelog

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
