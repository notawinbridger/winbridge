# Kernel integration: binfmt_misc and the optional module

## How `./program.exe` reaches WinBridge

1. `execve()` asks each registered binary-format handler in turn whether it
   accepts the file. `binfmt_elf` takes ELF, `binfmt_script` takes `#!`, and
   `binfmt_misc` takes files that match a registered rule.
2. A binfmt_misc rule `:name:M:offset:magic:mask:interpreter:flags` matches
   on magic bytes (`M`) or file extension (`E`). WinBridge uses
   `:winbridge:M::MZ::/usr/local/bin/winbridge-exec:`.
3. The kernel then runs the interpreter with the argument list
   `[interpreter, path-of-program, original-args...]`. Without the `P` flag,
   the original `argv[0]` is dropped. `winbridge-exec` (a symlink to
   `winbridge`) recognises its own name and treats `argv[1]` as the program.

The program file must have the executable bit set (`chmod +x`), as for any
`./program`. Double-clicking in a file manager does not use execve. It goes
through the XDG MIME association instead (ROADMAP milestone 2).

## Flags chosen

- No `C`: credentials would come from the program file. That is a privilege risk.
- No `O`: the handler opens the file itself by path.
- No `F`: `F` pins the interpreter binary when the rule is registered. That
  helps containers, but an updated `winbridge` binary would then only take
  effect after re-registering. This can be revisited later.

## Conflict with Wine's rule

The Arch `wine` package ships `/usr/lib/binfmt.d/wine.conf`, which contains
`:DOSWin:M::MZ::/usr/bin/wine:`. Two rules match the same magic. Which one
wins depends on registration order: per `fs/binfmt_misc.c`, a new entry is
added at the head of the list and the search starts at the head, so the most
recently registered rule wins. (This comes from reading the source. After
enabling, check it with `winbridge doctor`.)

`systemd-binfmt` loads the files sorted by name: `winbridge.conf` sorts before
`wine.conf`, so Wine's rule would load last and win. `integrate --enable`
therefore masks Wine's file with `/etc/binfmt.d/wine.conf -> /dev/null`, which
is the documented systemd override mechanism (binfmt.d(5)). It also
unregisters the live `DOSWin` entry. `--disable` reverses all of this.

## The optional kernel module (`kmod/`, since 0.7.0)

Until 0.6.0 the decision was "binfmt_misc only, no module". 0.7.0 adds an
optional out-of-tree module, `winbridge_binfmt`, installed through DKMS with
`winbridge kmod install`. binfmt_misc remains the default, and nothing
depends on the module.

### What it does

- It registers a binary-format handler with `insert_binfmt()`, which puts it
  at the head of the kernel's handler list. binfmt_misc is built into the Arch
  kernels (`CONFIG_BINFMT_MISC=y`), so it is registered at boot, before the
  module. The module is therefore asked first.
- It recognises files exactly. For PE files it follows `e_lfanew` to the
  `PE\0\0` signature and checks the machine (x86 or x86-64), the
  optional-header magic and the subsystem (Windows GUI or console). It accepts
  executables and DLLs. It also accepts `.msi` packages: OLE compound files
  whose name ends in `.msi`. binfmt_misc could not do this, because its rule
  only matches `MZ`.
- For a recognised file, it restarts the exec with the first runner the
  caller can execute (regular file, exec permission, not on a `noexec`
  mount; otherwise the next one is tried; looked up at every exec, in the
  caller's root and mount namespace):
  1. WinBridge: `winbridge-exec <program> <args>`, the same argument list as
     the binfmt_misc rule. Read-only parameter `interpreter`, default
     `/usr/local/bin/winbridge-exec`; set it empty to skip WinBridge.
  2. Plain Wine, so the module also works without WinBridge:
     `wine <program> <args>`, and `wine msiexec /i <package.msi> <args>`.
     DLLs are not passed to plain Wine (it cannot run them): `ENOEXEC`.
     Read-only parameter `wine`, a `:`-separated search list, default
     `/usr/bin/wine:/usr/local/bin/wine:/opt/wine-stable/bin/wine:/opt/wine-staging/bin/wine:/opt/wine-devel/bin/wine`.
  Set them in `/etc/modprobe.d/winbridge.conf`
  (`options winbridge_binfmt interpreter=... wine=...`).
  Credentials come from the runner, never from the program file.
- For anything else, or when no runner is installed, it returns `-ENOEXEC`
  before changing anything, so the next handler gets the file.
- `.msi` is decided by the name that was executed: a symlink `x.msi`
  pointing at an OLE file counts, a symlink without `.msi` does not.
- Kernels: built and VM-tested on 6.18 and 7.3. The kernel APIs it uses were
  checked against the 5.10, 6.10 to 6.14 and stable-branch sources, so 5.10 or
  newer should build; that is not tested. Releasing a runner it opened but did
  not use must undo exactly what `open_exec()` did, and that changed several
  times: `exe_file_allow_write_access()` where the header defines
  `FMODE_FSNOTIFY_HSM` (6.14+, and the 5.10.y, 5.15.y, 6.1.y and 6.12.105+
  stable backports), nothing on 6.11.0 to 6.11.10 and 6.12.0 to 6.12.1 (those
  never denied writes during exec), `allow_write_access()` otherwise. Getting
  it wrong leaves the runner's `i_writecount` raised for good; where exec
  denies writes, the runner then fails with `ETXTBSY` and every program falls
  through to the next runner.
- Where binfmt_misc is built as a module (not on Arch, where it is built in)
  and loads after `winbridge_binfmt`, it is consulted first, so a binfmt_misc
  `MZ` rule (e.g. Wine's) takes PE files before the module. Not verified on
  other distributions.

### Fallback order

| File | Module loaded | Module not loaded |
|---|---|---|
| PE exe (x86/x86-64, GUI/console) | module → `winbridge-exec` runs it (without WinBridge: `wine`) | binfmt_misc `MZ` rule → `winbridge-exec` |
| PE DLL | module → `winbridge-exec` explains that it is a library (exit 126); without WinBridge: `ENOEXEC` | binfmt_misc → same message |
| `.msi` | module → `winbridge-exec` installs it (`winbridge install`); without WinBridge: `wine msiexec /i` | not handled (no `MZ`): `execve` fails with `ENOEXEC` ("Exec format error") |
| DOS `MZ`, ARM64 PE, drivers, EFI images | module declines → binfmt_misc → `winbridge-exec` refuses with a clear message (exit 126) | same |

The binfmt_misc rule therefore stays registered (`winbridge integrate --enable`).
It is the fallback when the module is not loaded, for example on a kernel that
has no DKMS build.

### What it does NOT do

- It does not run Windows code natively, and it does not load PE images in the
  kernel. Windows programs still run in Wine or Proton, in user space, started by
  `winbridge-exec`. Running them natively would mean implementing the Windows
  loader and ABI in the kernel. The project rules exclude that, and it would
  be a large attack surface.
- It does not make programs start faster in any way that matters. It only
  saves one binfmt_misc lookup, while starting Wine takes far longer.

### Costs

- **Taint.** The module is out of tree, so the kernel sets taint flag `O`
  (bit 12) when it loads. The Arch kernels have `CONFIG_MODULE_SIG=y` without
  `_FORCE`, so an unsigned module loads but also sets `E` (bit 13). DKMS may
  sign the module with its own key (`/var/lib/dkms/mok.key`), but the kernel
  does not trust that key unless it is enrolled, so expect `E` as well
  (not verified on a real load yet). A tainted kernel is harder to get bug
  reports accepted for. `winbridge kmod status` shows the flags.
- **Lockdown and Secure Boot.** With lockdown `integrity` or `confidentiality`,
  or with `module.sig_enforce=1`, the kernel refuses the module.
  `winbridge kmod install --apply` checks this and refuses up front.
- **A rebuild for every kernel.** DKMS rebuilds the module for each installed
  kernel that has headers (`linux-headers`, `linux-lts-headers`). Its
  `dkms.conf` sets `AUTOINSTALL="yes"`, so kernel updates trigger a rebuild. A
  kernel without headers gets no build, and binfmt_misc handles programs
  there. `winbridge doctor` warns when the module is loaded but an installed
  kernel with headers has no build.
- **Crash risk.** A bug in a kernel module can crash or hang the whole system.
  A bug in `winbridge-exec` only fails that one launch. The module is
  deliberately small: it reads at most the PE headers and has no state. If it
  ever breaks booting, add `module_blacklist=winbridge_binfmt` to the kernel
  command line once, then remove it (RECOVERY.md, section 5).

### Install and remove

```sh
winbridge kmod status                 # no root needed
winbridge kmod install                # dry run: prints every command and file
sudo winbridge kmod install --apply
winbridge kmod remove                 # dry run
sudo winbridge kmod remove --apply
```

`install --apply` refuses to run unless a verified backup of the running
kernel exists (`sudo winbridge backup`), lockdown is `[none]`,
`sig_enforce` is off, and `dkms` is installed. It writes the sources to
`/usr/src/winbridge-binfmt-0.10.0/`, the DKMS source-tree convention
(dkms(8), `add`). It then runs `dkms add`, and
`dkms install -m winbridge-binfmt -v 0.10.0 -k <kernel>` for each kernel with
headers. It writes `/etc/modules-load.d/winbridge.conf` and runs
`modprobe winbridge_binfmt`. It stops at the first failure and prints what
was already done. `remove --apply` undoes all of this, and running it again
is safe.

**Tested so far:** the plans, DKMS status parsing and backup matching
(unit tests), and the dry run and `kmod status` on the development machine.
`--apply` has not been run there yet.

### Any distribution: `install.sh`

`install.sh` in the repository root is the one file to share. It is a POSIX
shell script that clones the git repository (`REPO_URL` at the top of the
file, branch `main`) **as the user who ran sudo/doas** (never as root) into
a temporary directory, and from that clone:

- builds WinBridge's command-line tool with Cargo as that user, and installs
  `winbridge` and `winbridge-exec` to `/usr/local/bin`;
- copies `kmod/` (module sources, version from its `dkms.conf`) to
  `/usr/src/winbridge-binfmt-<version>/` and builds the module.

The temporary clone is removed when the script exits. The files it installed are listed in
`/var/lib/winbridge-installer/installed-files`; `uninstall` removes exactly
those, never `~/.local/share/winbridge`.

With `--no-winbridge` it installs only the module, which then starts
programs with plain Wine. If neither WinBridge nor Wine is there, it says so
and offers to install Wine; the module stays inert until one exists.

```sh
sh install.sh status                       # no root needed
sudo sh install.sh                         # install: asks before changing anything
sudo sh install.sh uninstall
sudo sh install.sh --no-winbridge          # module only (still clones, for kmod/)
sudo sh install.sh --repo URL --ref v0.10.0 # another repository, tag or branch
```

It needs network access to the repository (or a local path for `--repo`).

- It needs git and a C compiler; building WinBridge also needs Rust 1.89 or newer. Missing
  git/gcc: it offers the distribution's package command. Rust: it offers the
  distribution package on Arch, Fedora, openSUSE, Alpine and Void. Debian,
  Ubuntu and Linux Mint ship an older rustc, so there it stops and shows the
  rustup command to run as your normal user; it never runs rustup itself.
- The Qt GUI is not built by the installer (it needs a newer Qt than most
  distributions ship); build it from the repository (README).

- Uses DKMS when present (rebuilt on kernel updates, every kernel with
  headers); otherwise builds for the running kernel only (`--no-dkms` forces
  this) and must be re-run after kernel updates.
- Missing headers: prints and offers to run the install command for Arch and
  Arch-likes, Debian/Ubuntu, Linux Mint (and LMDE), Fedora, RHEL-likes,
  openSUSE, Alpine and Void. Elsewhere it says what to install. Package
  commands run only after you confirm, with the terminal as input (safe
  when the installer is piped into `sh`).
- Under Secure Boot, lockdown or `module.sig_enforce=1` it needs DKMS, which
  signs the module with its own key; enrol that key once with
  `mokutil --import /var/lib/dkms/mok.pub`.
- Running it again upgrades: it builds the new version for the running kernel
  first, and only then removes every earlier version of the module from DKMS
  and `/usr/src`, so a failed build leaves the working module in place. WinBridge files from an earlier `--prefix`
  stay in the list of installed files, so `uninstall` still removes them.
- `--interpreter PATH` when `winbridge-exec` is somewhere unusual. A `wine`
  found in `PATH` outside the default list is added to the front of the
  `wine` list. Both go to `/etc/modprobe.d/winbridge.conf`, only when they
  differ from the module's defaults.
- Plain Wine shows its Wine Mono/Gecko setup dialog the first time it creates
  `~/.wine`; that is Wine, not the module.
- Unlike `winbridge kmod install`, it does not require a WinBridge kernel
  backup: it changes no kernel, initramfs or boot loader files.

Tests: `make -C kmod test` (no root; includes cloning a small local
repository), and `WB_TEST_E2E=1 sh kmod/test/installer_test.sh` (clones and
builds WinBridge into a temporary prefix). Tested for real on Arch only:
`sudo sh install.sh` with DKMS, plus the `--no-dkms` path of the earlier
embedded-source version. The other distributions'
package commands, Mint included, are covered by unit tests, not by real
installs.

## Kernel features that do matter

- `ntsync` (`CONFIG_NTSYNC=m`, `/dev/ntsync` present on this machine):
  kernel-side NT synchronisation primitives. Wine 10.15+ uses them when
  available, which speeds up games. `winbridge doctor` reports whether they
  are there.
- `CONFIG_BINFMT_MISC_BPF=y` is set in this kernel. It has not been
  investigated yet, and WinBridge does not use it.
