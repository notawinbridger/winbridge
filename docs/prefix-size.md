# Why a prefix takes 380 MiB, and what can be done

Measured with Wine 11.23 (Arch, WoW64 build) on 2026-11-28:

- A fresh prefix is 380 MiB. `drive_c/windows/system32` takes 169 MiB and
  `syswow64` 173 MiB.
- Those are 1,278 PE files (about 355 MB) that are **byte-identical copies** of
  `/usr/lib/wine/{x86_64,i386}-windows/*`. For example,
  `system32/kernelbase.dll` matches `cmp` with the built-in copy and has a
  link count of 1.

## Options considered

| Option | Verdict |
|---|---|
| Hard-link prefix files to `/usr/lib/wine` | Impossible: `fs.protected_hardlinks = 1` forbids linking files owned by root |
| Hard-link identical files across prefixes | Unsafe: a program or installer that writes a DLL in place would change every prefix at once |
| Reflinks (copy-on-write clones) | Implemented automatically. After the first `wineboot`, a per-runtime template is kept (as a reflink), and new prefixes are cloned from it. Tested on XFS: the second prefix plus the template used 5 MB, the second app started in 5 s instead of 25 s, and writes to a clone did not affect the template. On ext4, WinBridge falls back to `wineboot` and writes `.no-reflink` so it does not try again |
| Opt-in shared prefix | Implemented: `winbridge configure <app> --share-prefix-with <other>`. The apps keep their own settings but share one Windows installation |

`winbridge doctor` lists prefixes that no application uses any more, with
their size, so leftovers can be deleted.
