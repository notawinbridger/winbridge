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
  `recovery`, `integrate` (binfmt_misc handler).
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
