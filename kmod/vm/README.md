# winbridge_binfmt QEMU test harness

`run.sh` boots a kernel in QEMU with a tiny initramfs. The guest's PID 1
(`init.c`) loads `winbridge_binfmt.ko` with `interpreter=/fakeinterp wine=/nowine:/nx/fakewine::/fakewine:` and
checks the module against its contract. The module never touches the host
kernel. No root is needed.

## Run

    kmod/vm/run.sh                                   # /boot/vmlinuz-linux, kver from the image
    kmod/vm/run.sh --kernel /boot/vmlinuz-linux-lts --kver 6.18.66-1-lts
    kmod/vm/run.sh --ko /path/to/winbridge_binfmt.ko # prebuilt module (vermagic must match)
    kmod/vm/run.sh --no-module                       # harness self-test, no module

If `--ko` is not given, run.sh runs `make -C kmod KDIR=/lib/modules/<kver>/build`
first. Exit codes:

- 0: `WBTEST RESULT PASS`
- 1: a check failed
- 2: setup error
- 3: timeout, panic or no result (the last 50 console lines are printed)

The full console log is saved in `kmod/vm/out/console-<kver>[-nomod].log`.
run.sh uses KVM when `/dev/kvm` is accessible. Otherwise it uses TCG, which
takes about 15 s per run. `--timeout N` changes the 180 s limit.

Requirements: `gcc` with static glibc (`/usr/lib/libc.a`), `qemu-system-x86_64`,
one of `cpio`/`bsdcpio`/`bsdtar`, `wine` (for the PE samples in `/usr/lib/wine`),
and kernel headers for the target kver.

## What is checked

binfmt_misc is never mounted, so only the module can claim PE/MSI files.

| Phase | Checks |
|---|---|
| before load | Every PE/MSI/negative sample gives `ENOEXEC`. A PE on a `noexec` mount gives `EACCES`. The ELF and `#!` script still run. A setuid-root ELF elevates (this proves setuid works in the guest). |
| load | `finit_module` succeeds. `/sys/module/winbridge_binfmt/parameters/interpreter` reads `/fakeinterp`. |
| dispatch | x86_64 exe (Wine `secedit.exe`), x86_64 DLL (`shfolder.dll`), i386 exe, `far.exe` (the same headers at `e_lfanew` 0x1000, past the 256-byte `bprm->buf`, so the module reads them with `kernel_read`), `x.msi` and `UPPER.MSI` (OLE magic) run `/fakeinterp` with argv exactly `[/fakeinterp, <path>, a1, "a 2"]`. The original argv[0] is dropped. |
| rejected | These give `ENOEXEC`: OLE magic named `.doc`, a DOS-only MZ stub, a PE truncated inside the signature, a PE truncated inside the optional header, a native-subsystem DLL (`vga.dll`), a PE with machine ARM64, and `far.exe` cut inside its optional header. |
| paths | `./x64.exe` from cwd `/t` gives argv[1] `./x64.exe`. A symlink to a PE gives the symlink path. The `.msi` test uses the name that was exec'd: `link.msi -> x.doc` is dispatched, `link-noext -> x.msi` gets `ENOEXEC`. A `#!/t/x64.exe` script gives `[/fakeinterp, /t/x64.exe, /t/pe-script, a1, a 2]`. A root-owned 0711 PE run as uid 65534 is dispatched, and the runner then gets `EACCES` opening it. A PE on a `noexec` mount still gives `EACCES` (the module is never asked). |
| unaffected | ELF, `#!` script and the setuid ELF control still behave normally with the module loaded. |
| setuid | A root-owned 06755 PE run as uid 65534 makes fakeinterp report euid=egid=65534 (no elevation). |
| execveat | With an `O_CLOEXEC` fd and `AT_EMPTY_PATH`, the result is `ENOENT`, and afterwards `/fakeinterp` can be opened for writing and still runs (the opened runner was released exactly once: a double release gives `ETXTBSY`). With a plain fd, it runs with argv[1] = `/dev/fd/N`. |
| Wine fallback | `/fakeinterp` with mode 0644, or replaced by a directory, is skipped. With `/fakeinterp` renamed away, programs go to `/fakewine` (`/nowine` does not exist, `/nx/fakewine` is on a `noexec` mount): `[/fakewine, path, a1, a 2]`, `.msi` as `[/fakewine, msiexec, /i, path, a1, a 2]`. DLLs and `.doc` get `ENOEXEC`. |
| no runner | With `/fakewine` also gone, every file gets `ENOEXEC`. After restoring both, the PE runs through `/fakeinterp` again. |
| unload | `delete_module(O_NONBLOCK)` returns 0, sysfs dir is gone, PE/MSI give `ENOEXEC` again. |
| params | After unload: 9 runners fail with `E2BIG`, 8 load and the last one is used, a relative `wine` entry fails with `EINVAL`. `interpreter=` (empty) sends exes to Wine and gives DLLs `ENOEXEC`. |
| dmesg | `/dev/kmsg` has no `WARNING:`, `BUG:`, `Oops`, GPF, `Call Trace:` or panic lines. |

Files: `run.sh` (host side), `init.c` (guest PID 1), and `fakeinterp.c`
(prints argv, uid/gid and whether argv[1] can be opened, then exits 42).
