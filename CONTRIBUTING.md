# Contributing

## Build and test

```sh
cargo build
cargo test            # unit tests; Wine-dependent tests skip when Wine is absent
cargo clippy --all-targets
```

End-to-end check without touching your real WinBridge data:

```sh
export WINBRIDGE_HOME=$(mktemp -d)
mkdir -p "$WINBRIDGE_HOME/app" && cp /usr/lib/wine/x86_64-windows/cmd.exe "$WINBRIDGE_HOME/app/tool.exe"
target/debug/winbridge run "$WINBRIDGE_HOME/app/tool.exe" -- /c "echo ok & exit 7"; echo $?   # prints ok, then 7
```

Kernel module (`kmod/`; needs the running kernel's headers; never load it from a test):

```sh
make -C kmod            # builds winbridge_binfmt.ko against /usr/lib/modules/$(uname -r)/build
make -C kmod test       # userspace unit tests for wb_pe.h (gcc, ASan/UBSan)
make -C kmod clean
```

`cargo build` embeds `kmod/winbridge_binfmt.c`, `wb_pe.h`, `Makefile` and `dkms.conf`
(`include_str!`), so those four files must exist. If you change `PACKAGE_VERSION`
in `dkms.conf`, change `kmod::VERSION` and `SRC_DIR` too (a test checks this).

GUI tests (Qt Quick Test, against the real CLI in a throwaway home):

```sh
cmake -S gui -B gui/build -G Ninja && cmake --build gui/build
gui/tests/run.sh target/debug/winbridge gui/build/tst_gui
# or: ctest --test-dir gui/build (runs run.sh with -DWINBRIDGE_CLI, default target/release/winbridge)
```

GUI rendering check (no display needed):

```sh
cmake -S gui -B gui/build -G Ninja && cmake --build gui/build
for i in 0 1 2 3 4 5 6; do
  QT_QPA_PLATFORM=offscreen WINBRIDGE_GUI_PAGE=$i WINBRIDGE_GUI_SCREENSHOT=/tmp/page$i.png gui/build/winbridge-gui
done   # any QML error is printed; inspect the PNGs
```

## Rules

- Never claim a feature works without a test or a recorded manual run.
- Anything that writes outside `$HOME` must be an explicit, root-only command,
  print what it changes, and have an undo path documented in RECOVERY.md.
- Never modify the running kernel, `/boot`, GRUB, or NVRAM boot entries from code
  paths that run implicitly.
- Parsing code treats input as hostile: bounds-check, cap loops, no `unsafe`.
- Keep dependencies minimal (Rust: clap, serde, serde_json, sha2, libc; GUI: Qt 6 only;
  external tools: curl, tar, gpgv, bwrap, osslsigncode; dkms and modprobe for `kmod`).
- Update CHANGELOG.md and the relevant doc with every change.
