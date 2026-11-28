# Kernel integration: research and decision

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

## Why there is no custom kernel module (yet)

What a module could add compared with binfmt_misc:

- **Recognising PE exactly** (by following `e_lfanew` to the `PE\0\0`
  signature) instead of only matching `MZ`. The handler already does this in
  user space and gives better error messages there.
- **Saving one interpreter exec:** a few milliseconds. Starting Wine itself
  takes far longer than that.
- **Loading PE images natively in the kernel:** this would mean implementing
  the Windows loader and ABI in the kernel. The project rules exclude it, and
  it is a large attack surface.

Costs of a module on this machine:

- It is out of tree. The kernel has `CONFIG_MODULE_SIG=y` without `_FORCE`,
  so an unsigned module loads but taints the kernel.
- It needs a rebuild (DKMS) for every kernel update, on two kernels (`linux`
  and `linux-lts`).
- A bug in the module can crash the whole system, while a bug in the handler
  only fails that one launch.

**Decision:** keep using binfmt_misc. Reconsider only if a concrete need
appears that user space cannot meet. Any experiment would be built for a
separate test kernel and never installed as the default boot entry.

## Kernel features that do matter

- `ntsync` (`CONFIG_NTSYNC=m`, `/dev/ntsync` present on this machine):
  kernel-side NT synchronisation primitives. Wine 10.15+ uses them when
  available, which speeds up games. `winbridge doctor` reports whether they
  are there.
- `CONFIG_BINFMT_MISC_BPF=y` is set in this kernel. It has not been
  investigated yet, and WinBridge does not use it.
