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
