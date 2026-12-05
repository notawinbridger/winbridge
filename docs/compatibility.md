# Compatibility reports

Programs tested with WinBridge. A profile goes into `profiles/` only when a
program needs non-default settings. None of the programs below needed one.

## Test setup (2026-11-28)

- Arch Linux, kernel 7.3.6, Wine 11.23 (system, WoW64), WinBridge 0.6.0
- Every run was confined: `isolation = bwrap`, `network = off`, the sandbox on
  (no `Z:`, no `$HOME` links). Each app had its own prefix.
- Downloads came from the official sources over HTTPS and were verified before use (below).
- GUI programs were started with Wine's `null` graphics driver
  (`HKCU\Software\Wine\Drivers\Graphics=null`), so no window was shown. This
  proves the program starts and keeps running without errors. It does **not**
  prove the window looks or behaves correctly.

| Program | File (SHA-256) | Verification | Test | Result |
|---|---|---|---|---|
| PuTTY 0.85 `plink.exe` | `969f3687…6f39c75` | matches `sha256sums` from the.earth.li; Authenticode OK (system CA bundle) | `plink -V`; SSH to an unresolvable host with network off | **works**: prints its version (exit 0); clean "Host not found" (exit 1) |
| PuTTY 0.85 `putty.exe` | `d01fdb5a…a26c87` | matches `sha256sums` | GUI start-up, 10 s | **starts**: no Wine errors, clean stop |
| 7-Zip 26.06 x64 installer | `9b697f65…f40f42ec` | matches the GitHub release asset digest; upstream ships it unsigned | `install -- /S`; `7z a` then `7z x` of 200 kB of random data | **works**: silent install; main program detected as `7zFM.exe` (`Uninstall.exe` skipped); round trip byte-identical |
| Notepad++ 8.9.9.1 x64 installer | `ce3267f5…3efc3152` | matches the release `checksums.sha256` and the GitHub digest; Authenticode chain not anchored in the system CA bundle (not a tamper indication) | `install -- /S`; GUI start-up, 11 s | **works/starts**: silent install, `notepad++.exe` registered (x86-64), no Wine errors, clean stop |

The Visual C++ v14 Redistributable (x64 and x86) was installed through
`winbridge redist`. It returned exit code 0 both on the first install and when
the same version was installed again.

## Direct3D and .NET (2026-12-05)

- Arch Linux, kernel 7.3.6, AMD Radeon R7 (Carrizo APU, RADV/radeonsi, Mesa 26.3.1), Wine 11.23
  (system) and GE-Proton11-14, WinBridge 0.9.0.
- Every run was confined (`isolation = bwrap`, `network = off`, sandbox on), with a real display
  this time: the Direct3D results were read from screenshots, from each program's own report of
  its renderer, and from the DLLs mapped into the running process (`/proc/<pid>/maps`).
- Downloads came from the official sources over HTTPS and were checked before use.

| Program | File (SHA-256) | Verification | Test | Result |
|---|---|---|---|---|
| KeePass 2.62 `.msi` (.NET Framework, WinForms) | `9130dc16…e12c27f1` | matches keepass.info/integrity.html | `chmod +x` + `./KeePass-2.62.msi` (kernel module); `install -- /qn`; `redist install <app> mono`; start | **works**: `./setup.msi` opens the setup wizard through WinBridge's installer path; silent install registers `KeePass.exe`; Wine Mono 11.3.0 installs (exit 0); KeePass starts on Wine Mono and shows its first-run dialog |
| Wine Mono 11.3.0 | `df2dfc16…89d418d3` | matches the SHA-256 in Wine 11.23's `appwiz.cpl` (pacman-signed package) | `winbridge redist install <app> mono` (downloads and checks it itself) | **works**: verified, installed into the prefix in about 1 minute |
| Godot 4.7.2 (x86-64) | `731980f9…aca1e953` (zip) | GitHub asset digest and `SHA512-SUMS.txt` | Project Manager with the default renderer, and with `--rendering-driver d3d12` | **works** by default (OpenGL 4.6 "Compatibility" renderer on Wine 11.23). Forced Direct3D 12: on Wine 11.23 (vkd3d) the device is created but compute pipelines fail and the window stays blank; on GE-Proton11-14 (vkd3d-proton, `d3d12.dll`/`d3d12core.dll` loaded) it draws correctly |
| PPSSPP 1.20.4 x64 | `fbc9cd2f…4f17ff93` (zip) | GitHub asset digest | main menu with `--graphics=directx11` | **works** on both: Wine 11.23 (wined3d over OpenGL) and GE-Proton11-14 (DXVK `d3d11.dll`); PPSSPP reports "Direct3D 11". This version has no Direct3D 9 backend |

None of these needed a profile: their defaults work. A program that forces Direct3D 12 should be
pinned to Proton on GPUs like this one (`configure <app> --runtime proton-…`).

Notes from these runs:
- A console program started through Proton gets its own console window; its output does not
  reach WinBridge's log. Start the GUI build of such programs under Proton.
- A Proton prefix is created by Proton's launcher, a Python script (`python3` from `PATH`).
