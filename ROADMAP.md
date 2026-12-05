# Roadmap

## Milestone 0: safety (done 2026-11-28)
- [x] System inspection; verified kernel/boot backup in `/var/backups/winbridge-kernel-backup/`
- [x] `RECOVERY.md`, reviewed and approved
- [x] Fallback kernel `linux-lts` installed (GRUB entry pending approval)

## Milestone 1: CLI runtime manager (done, this release)
- [x] PE analyzer with fuzz-style robustness tests
- [x] Wine/Proton discovery and automatic selection
- [x] Per-app prefixes, sandbox (no `Z:`, no `$HOME` links), DLL overrides, env, profiles
- [x] run / install / inspect / list / runtimes / configure / logs / doctor / remove
- [x] backup / restore (verified, saves the current files first) / recovery
- [x] update: package check (`checkupdates`), SHA-512-verified GE-Proton download
- [x] binfmt_misc integration (`integrate --enable/--disable`), `winbridge-exec` entry point
- [x] Enable binfmt on the development machine (approved and verified 2026-11-28)
- [x] GRUB entry for linux-lts; default kept on `linux` by entry ID (approved 2026-11-28)

## Milestone 2: desktop integration and GUI (done, except as noted)
- [x] MIME association so double-clicking `.exe`/`.msi` uses WinBridge (`integrate --desktop`)
- [x] `winbridge open`: installs installers, runs programs, notifies on errors
- [x] Icon extraction from PE resources (RT_GROUP_ICON to .ico) for menu entries
- [x] Qt 6 / QML GUI driven by `winbridge … --json`: apps, inspect, runtimes,
      logs, system (kernel/binfmt/backups/recovery/doctor), settings
- [x] Automated GUI tests (Qt Quick Test, 30 cases against the real CLI plus 1 against a fake CLI: `gui/tests/run.sh`)
- [x] Proton tested end to end with GE-Proton11-14 (unconfined and under bwrap)

## Milestone 3: isolation and robustness (done, except as noted)
- [x] Optional bubblewrap confinement (`--isolation bwrap`), tested with real commands inside the sandbox
- [x] Network-off option per app (`--network off`, bwrap without `--share-net`)
- [x] Prefix size investigated (docs/prefix-size.md); opt-in shared prefix (`--share-prefix-with`)
- [x] Reflink prefix templates on btrfs/XFS (automatic; tested on an XFS image: a second prefix cost 5 MB instead of 380 MB)
- [x] `doctor` reports unused prefixes and whether bubblewrap is usable
- [x] File locking on `apps.json` (`AppDb::update`, `flock` via `File::lock`)
- [x] `winbridge stop <app>`, running state in `list` and the GUI (PID + start time, safe against PID reuse)
- [x] SIGTERM/SIGHUP (and SIGINT for confined runs) to winbridge stop the program
- [x] "Stopped by user" recorded in run history
- [x] Game controller passthrough in bwrap (`--controllers on`: /dev/input, hidraw, /run/udev)
- [x] Recursive dependency checks: native DLLs in the program directory and the prefix are followed
- [x] Redistributable helpers: `winbridge redist install <app> vcrun-x64 vcrun-x86`, Authenticode-verified
      with `osslsigncode` against pinned Microsoft roots (signer must be Microsoft Corporation)

## Milestone 4: runtime provisioning (done, except as noted)
- [x] Wine builds from the Arch Linux Archive, `gpgv`-verified against pacman's keyring, revoked keys rejected
- [x] Per-app pinned runtime versions; `runtimes --remove` / `--gc` (refuses runtimes in use)
- [x] Profile management and verified import (pinned SHA-256 or OpenPGP signature); bundles of several profiles
- [x] "Stopped by user" recorded in run history
- [x] Publishing tooling for a signed collection: `profiles bundle`, `scripts/sign-profiles.sh`, `profiles/`
- [x] Real programs tested (docs/compatibility.md): PuTTY, 7-Zip, Notepad++ all work with default
      settings, so the collection correctly holds no profiles yet
- [x] Wine Mono for .NET programs: `redist install <app> mono`, verified against the app's Wine
- [x] Direct3D and .NET programs tested (docs/compatibility.md): KeePass 2.62 on Wine Mono, Godot 4.7.2
      (OpenGL by default; forced Direct3D 12 needs Proton here), PPSSPP 1.20.4 (Direct3D 11 on Wine and DXVK).
      None needed a profile
- [ ] More programs, especially commercial Direct3D 9/11 games, where profiles are more likely to be needed
- [x] Missing shared libraries of a runtime are detected (`doctor`, and after `update --wine`)

## Research track (no system changes without approval)
- [x] Kernel: optional PE/MSI recognition module `winbridge_binfmt` (`kmod/`, DKMS) with
      `winbridge kmod status|install|remove` (dry run by default, `--apply` as root, backup required).
      It only dispatches to `winbridge-exec`; Windows code still runs in Wine.
      binfmt_misc stays as the fallback (docs/kernel-integration.md)
- [x] Kernel module installed on the development machine (by `install.sh`, DKMS, both kernels); 0.7 to 0.8
      upgrade run for real; `kmod install --apply` run (backup verified, 52623 files); taint flags confirmed
      (12288 = O + E); pacman's DKMS hooks present and `AUTOINSTALL="yes"`
- [x] `kmod remove --apply` and `kmod install --apply` run for real (2026-12-05); `./KeePass-2.62.msi`
      started through the module opens the setup wizard via WinBridge's installer path
- [ ] Kernel module: confirm the DKMS rebuild after a real kernel update
