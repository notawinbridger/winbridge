# WinBridge

Run Windows `.exe` and `.msi` programs on Linux as if they were native:
WinBridge analyzes the file, picks a compatibility runtime (Wine or Proton),
creates an isolated prefix per application, configures it, launches the
program and supervises it, with logs and run history.

Status: **all planned milestones done** (see [ROADMAP.md](ROADMAP.md) for the open items). See [ROADMAP.md](ROADMAP.md).
For system recovery see [RECOVERY.md](RECOVERY.md) (a template: save a filled-in copy as `/etc/winbridge/RECOVERY.md`).

## What works today (tested on Arch Linux, Wine 11.23 WoW64)

- `winbridge run program.exe [-- args]`: automatic architecture detection,
  runtime selection, prefix creation, sandbox, exit-code passthrough, logs.
- `winbridge install setup.exe [-- /S]`: runs the installer in a fresh prefix,
  finds the program it installed (skipping uninstallers/updaters), registers
  it and adds a desktop menu entry.
- `winbridge inspect file.exe`: PE analysis (x86 / x86-64 / ARM64 / ARM64X,
  subsystem, .NET, installer type: NSIS, Inno Setup, WiX Burn, InstallShield,
  7-Zip SFX, admin manifest, overlay) and DLL dependency resolution against the
  program directory, the prefix and the runtime's built-in DLLs, with advice
  for missing redistributables.
- `list`, `runtimes`, `configure`, `logs`, `doctor`, `remove`, `update`
  (package update check, verified GE-Proton download), `backup`, `restore`,
  `recovery`, `integrate` (binfmt_misc handler), `kmod` (optional kernel module).
- `winbridge-exec` mode: the binfmt_misc entry point used for `./program.exe`
  (enabled and verified on the development machine).
- Double-click: `winbridge integrate --desktop on` makes `.exe`/`.msi` files
  open with `winbridge open`, which installs installers and runs everything
  else. Errors show up as desktop notifications.
- Menu entries for installed apps use the program's own icon, extracted from
  its PE resources.
- `winbridge-gui` (Qt 6 / QML): applications, inspection, runtimes and
  GE-Proton download, logs, system status (kernel integration, backups,
  recovery, diagnostics), and global settings. It drives the real CLI
  (`winbridge … --json`).

- Optional confinement: `winbridge configure <app> --isolation bwrap [--network off]`
  (see [docs/security.md](docs/security.md)); `winbridge stop <app>`; shared
  prefixes (`--share-prefix-with`) to save disk space.

- Runtime provisioning: any Wine version from the Arch Linux Archive
  (`winbridge update --list-wine`, `--wine 11.22`), checked against pacman's
  keyring with `gpgv`; per-app pinning (`configure <app> --runtime wine-11-22`);
  `runtimes --remove ID` / `--gc` deletes only WinBridge-installed runtimes
  that nothing uses.
- Compatibility profiles: `winbridge profiles list|add|remove|match|import`.
  Imports must be verified (`--sha256`, or `--sig` + `--keyring`).

- `winbridge redist install <app> vcrun-x64 vcrun-x86`: Microsoft's Visual C++ runtime,
  Authenticode-verified before it runs (needs `osslsigncode`).

Tested programs: see [docs/compatibility.md](docs/compatibility.md).

Proton was tested with GE-Proton11-14. Proton's `steam.exe` launcher does not
forward console output, so console programs should use Wine (automatic
selection only picks Proton for Direct3D programs).

## Install (from source)

```sh
cargo build --release
sudo install -Dm755 target/release/winbridge /usr/local/bin/winbridge
sudo ln -sf winbridge /usr/local/bin/winbridge-exec
```

GUI (needs `qt6-declarative`, `cmake`, `ninja`):

```sh
cmake -S gui -B gui/build -G Ninja -DCMAKE_BUILD_TYPE=Release && cmake --build gui/build
sudo install -Dm755 gui/build/winbridge-gui /usr/local/bin/winbridge-gui
install -Dm644 data/winbridge-gui.desktop ~/.local/share/applications/winbridge-gui.desktop
```

Double-click association for this user: `winbridge integrate --desktop on`.

Make `./program.exe` start through WinBridge (system change: registers a
binfmt_misc rule and masks Wine's own `DOSWin` rule; undo with `--disable`):

```sh
sudo /usr/local/bin/winbridge integrate --enable
winbridge doctor
```

### Optional kernel module (since 0.7.0)

`kmod/` contains `winbridge_binfmt`, an out-of-tree kernel module. It
recognises PE programs and DLLs, and `.msi` packages, when they are executed,
and hands them to `winbridge-exec`. It is not required. It adds exact
recognition in the kernel, and `./setup.msi` support (binfmt_misc only sees
`MZ`). It does not run Windows code natively: programs still run in Wine. The
costs are a tainted kernel (out of tree, unsigned), a DKMS rebuild for every
kernel, and the risk that a module bug crashes the system. Read
[docs/kernel-integration.md](docs/kernel-integration.md) before installing it.
Keep the binfmt_misc rule above enabled: it is the fallback when the module
is not loaded.

Needs `dkms` and the headers of each kernel (`linux-headers`,
`linux-lts-headers`), a verified backup of the running kernel, and no kernel
lockdown or signature enforcement:

```sh
winbridge kmod status                 # state, DKMS builds per kernel, taint, lockdown
sudo winbridge backup                 # required before installing
winbridge kmod install                # dry run: prints every command and file
sudo winbridge kmod install --apply   # DKMS build for each kernel with headers, autoload, modprobe
```

Uninstall (running it again is safe):

```sh
winbridge kmod remove                 # dry run
sudo winbridge kmod remove --apply    # modprobe -r, dkms remove --all, delete sources and autoload file
```

Other distributions, or without Rust: the single-file installer. Download it,
read it (it runs as root), then run it:

```sh
curl -fLO https://raw.githubusercontent.com/notawinbridger/winbridge/main/kmod/winbridge-kmod-installer.sh
less winbridge-kmod-installer.sh
sudo sh winbridge-kmod-installer.sh
```

The installer is
`kmod/winbridge-kmod-installer.sh` (`sudo sh winbridge-kmod-installer.sh`,
`... uninstall`, `... status`). It also builds and installs WinBridge from
its git repository (as your user, not root), and uses DKMS when available.
With `--no-winbridge` it installs only the module, which then starts
programs with plain Wine. Supported: Arch, Debian, Ubuntu, Linux Mint,
Fedora, RHEL-likes, openSUSE, Alpine, Void (tested on Arch). See
[docs/kernel-integration.md](docs/kernel-integration.md).

Recovery without WinBridge, including `module_blacklist=winbridge_binfmt` at
boot: [RECOVERY.md](RECOVERY.md), section 5.

## Usage

```sh
winbridge inspect ~/Downloads/tool.exe
winbridge run ~/Downloads/tool.exe -- --some-arg
winbridge install ~/Downloads/setup.exe --name "My App"
winbridge run --app "My App"
winbridge run --prefix-of "My App" ~/Downloads/vc_redist.x64.exe
winbridge configure "My App" --runtime wine-system --dll d3d9=n,b --env DXVK_HUD=1
winbridge configure --global --sandbox off
winbridge logs "My App"
winbridge remove "My App"
```

Most read commands take `--json` (for scripts and the GUI).

## Files

| Path | Content |
|---|---|
| `~/.config/winbridge/config.json` | global settings |
| `~/.config/winbridge/profiles/*.json` | compatibility profiles ([docs/profiles.md](docs/profiles.md)) |
| `~/.local/share/winbridge/apps.json` | registered applications |
| `~/.local/share/winbridge/prefixes/<id>/pfx` | one Wine prefix per application |
| `~/.local/share/winbridge/runtimes/` | runtimes downloaded by WinBridge |
| `~/.local/state/winbridge/logs/<id>/` | one log per run; `history.jsonl` |
| `/var/backups/winbridge-kernel-backup/` | kernel/boot backups (root) |
| `/usr/src/winbridge-binfmt-0.7.0/`, `/etc/modules-load.d/winbridge.conf` | kernel module sources (DKMS) and autoload (root, `winbridge kmod install --apply`) |

`WINBRIDGE_HOME=/some/dir` keeps everything under one directory (tests, portable use).

## Security

WinBridge refuses to run Windows programs as root. Read
[docs/security.md](docs/security.md) for what the sandbox does and does not protect.

## License

GPL-2.0-or-later. See [LICENSE](LICENSE).

## Documentation

[ARCHITECTURE.md](ARCHITECTURE.md) · [ROADMAP.md](ROADMAP.md) ·
[CHANGELOG.md](CHANGELOG.md) · [CONTRIBUTING.md](CONTRIBUTING.md) ·
[RECOVERY.md](RECOVERY.md) · [docs/](docs/)
