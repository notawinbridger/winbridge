# Security model

Windows programs are untrusted code.

## What WinBridge does

- **Never runs Windows programs as root.** `run`, `install` and `remove`
  refuse to start when the effective UID is 0. The binfmt rule has no `C`
  flag, so a setuid bit on a `.exe` file grants nothing.
- **One prefix per application.** A program cannot change another program's
  prefix through Windows APIs.
- **Sandbox (default on):**
  - removes the `Z:` drive, which normally exposes `/`;
  - replaces the `Desktop`, `Documents`, `Downloads` and similar symlinks that
    point into `$HOME` with plain folders inside the prefix;
  - maps only the program's own directory as `W:`.
- **Input validation:** DLL override names and modes and environment
  variable names are checked, so a profile cannot inject extra
  `WINEDLLOVERRIDES` entries or malformed environment syntax. The PE parser
  is bounds-checked, contains no `unsafe` code, and is tested against
  truncated and corrupted input.
- **Downloads:** HTTPS only (`curl --proto =https`). GE-Proton tarballs are
  verified against the release's SHA-512 file before unpacking. Unpacking
  uses GNU tar, which strips absolute paths and refuses `..` members, with
  `--no-same-owner`. Nothing downloaded is executed during installation.
- **Deletion safety:** `remove` only deletes directories inside
  `~/.local/share/winbridge/prefixes/`. It never follows symlinks
  (`dosdevices/z:` points to `/`).

## Isolation with bubblewrap (opt-in)

`winbridge configure <app> --isolation bwrap` (or `configure --global --isolation bwrap`)
runs the program in Linux namespaces through `bwrap`. This is a real boundary,
because it also applies to direct Linux system calls.

| Inside the sandbox | Access |
|---|---|
| `$HOME` | empty private tmpfs (only the app's prefix and your fonts are bound in) |
| the app's prefix directory | read-write |
| the program's own directory (if outside the prefix) | read-only |
| `/usr`, `/etc`, `/sys`, the runtime | read-only |
| `/tmp`, `$XDG_RUNTIME_DIR` | private tmpfs |
| devices | GPU (`/dev/dri`, NVIDIA nodes), `/dev/ntsync` only |
| sockets | X11 display, Wayland, PipeWire, PulseAudio; no D-Bus |
| processes | own PID namespace; cannot see or signal your other processes |
| network | shared by default; `--network off` leaves only loopback |
| terminal | `--new-session` blocks keystroke injection (TIOCSTI) |
| environment | filtered: locale, display/audio, Wine/Proton/DXVK/VKD3D and GPU driver variables pass; tokens, API keys, `SSH_AUTH_SOCK`, D-Bus addresses do not (`sandbox::env_allowed`). Per-app `env` settings are always passed |

Each guarantee in this table is covered by a test that runs real commands
inside the same sandbox (`crates/winbridge/src/sandbox.rs`): home is empty,
the prefix is writable, `/usr` is read-only, there is only loopback without
network, there is a private PID namespace, and the X11 and Wayland
connections still work with network off.

Remaining gaps:

- **X11 is not isolated from other X11 clients.** A program with an X11
  connection can read other X11 windows' input and contents (this is how X11
  works). Wine's Wayland driver avoids this but is not the default yet.
- `--controllers on` passes in `/dev/input`, `/dev/hidraw*` and `/run/udev`. Only the
  devices your user can already open are usable (on systemd, logind grants
  access to game controllers but not to keyboards), but enable it only for
  programs that need a controller.
- The program's directory is read-only. Portable programs that write next to
  themselves need `--isolation none`, or must be installed into the prefix.
- It is opt-in. The default is `none`, because some launchers and DRM need
  more than the sandbox allows.

## What it does NOT protect against (without bubblewrap)

**Wine is not a sandbox.** Without `--isolation bwrap`, a Windows program can
issue Linux system calls directly with all the rights of your user account:
it can read `$HOME`, open network connections, and talk to the X11/Wayland
session. Removing `Z:` only stops normal Windows file APIs from browsing the
Linux filesystem.

**Wine packages from the Arch Linux Archive** are verified with `gpgv` against
pacman's own keyring (`/etc/pacman.d/gnupg/pubring.gpg`), so they get the same
trust as a normal `pacman -U`. Keys listed in
`/usr/share/pacman/keyrings/archlinux-revoked` are rejected. Unlike pacman,
`gpgv` does not evaluate the keyring's trust levels: it accepts any key in that
keyring that has not been revoked.

**Redistributables** (`winbridge redist`) are only run after all of the following pass:
- the download used HTTPS and ended on a `*.microsoft.com` host;
- `osslsigncode` verified the Authenticode signature, the timestamp and the CRLs against the
  pinned Microsoft roots: Root CA 2010, Root CA 2011 and Time Stamp Root 2014 (thumbprints
  checked against microsoft.com/pkiops on 2026-11-28; SHA-256 pinned in `redist.rs` and tested);
- the signer is `CN=Microsoft Corporation, O=Microsoft Corporation`.

"Microsoft Identity Verification Root 2020" is excluded, because it certifies third parties.
Tested: a genuine installer passes, a copy with one changed byte fails (digest MISMATCH), and a
bundle without Root 2011 fails the chain.

**Wine Mono** (`winbridge redist install <app> mono`) is not from Microsoft. Its version and
SHA-256 are read from the `appwiz.cpl` of the app's Wine runtime, the values Wine itself checks
its Mono download against; that file came with the distribution's signed Wine package. The
download (HTTPS, dl.winehq.org) must match one of the SHA-256 values in that file, or it is
deleted. Proton runtimes are refused (Proton brings its own).

**Profile imports** are refused unless they are verified, either by a SHA-256
you obtained from a trusted source, or by an OpenPGP signature checked
against a keyring you chose.

**Checksums are not signatures.** The GE-Proton checksum comes from the same
GitHub release as the tarball. It detects corrupted or truncated downloads,
but not a compromised release.
