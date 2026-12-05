//! File classification and DLL dependency resolution.

use crate::runtime::Runtime;
use crate::util::{find_ci, Result};
use serde::Serialize;
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use winbridge_pe::{Arch, PeInfo};

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum FileKind {
    Pe(Box<PeInfo>),
    /// Windows Installer package (OLE compound file); run with `msiexec /i`.
    Msi,
    /// MZ without a PE header: 16-bit DOS program (Wine cannot run these; use DOSBox).
    Dos,
    Other,
}

const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

pub fn classify(path: &Path) -> Result<FileKind> {
    let f = std::fs::File::open(path).map_err(|e| format!("opening {}: {e}", path.display()))?;
    let mut head = [0u8; 8];
    let n = winbridge_pe::Source::read_at(&f, 0, &mut head)?;
    if n == 8 && head == OLE_MAGIC && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("msi")) {
        return Ok(FileKind::Msi);
    }
    match winbridge_pe::parse(&f) {
        Ok(pe) => Ok(FileKind::Pe(Box::new(pe))),
        Err(winbridge_pe::Error::NotMz) => Ok(FileKind::Other),
        Err(winbridge_pe::Error::NotPe) => Ok(FileKind::Dos),
        Err(e) => Err(format!("{}: {e}", path.display()).into()),
    }
}

/// Installer either by format or by name (`setup.exe`, `foo_installer.exe`).
pub fn looks_like_installer(path: &Path, kind: &FileKind) -> bool {
    match kind {
        FileKind::Msi => true,
        FileKind::Pe(pe) => {
            let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            pe.installer.is_some() || name.contains("setup") || name.contains("install")
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DepStatus {
    /// Shipped next to the program.
    AppDir,
    /// Present in the prefix's Windows system directory.
    Prefix,
    /// Provided by the runtime's built-in DLLs.
    Builtin,
    /// API-set contract; Wine resolves these through its apiset schema.
    ApiSet,
    Missing,
}

#[derive(Debug, Clone, Serialize)]
pub struct Dep {
    pub name: String,
    pub status: DepStatus,
    pub path: Option<PathBuf>,
    /// Which module imports it (the program itself, or a DLL from its directory).
    pub needed_by: String,
    pub hint: Option<String>,
}

/// Advice for a DLL nobody provides.
pub fn missing_hint(dll: &str) -> String {
    let d = dll.to_ascii_lowercase();
    let starts = |p: &str| d.starts_with(p);
    if starts("msvcr") || starts("msvcp") || starts("vcruntime") || starts("concrt") || starts("mfc") || starts("vcomp") {
        "Microsoft Visual C++ runtime: run the matching vc_redist installer in this app's prefix (`winbridge run --prefix-of <app> vc_redist.x64.exe`)".into()
    } else if starts("d3dx") || starts("xinput") || starts("xaudio") || starts("x3daudio") || starts("d3dcompiler") || starts("xactengine") {
        "DirectX redistributable component: run Microsoft's DirectX end-user runtime installer in this app's prefix".into()
    } else if d == "mscoree.dll" {
        ".NET program: `winbridge redist install <app> mono` (or install the distribution's wine-mono package)".into()
    } else if starts("steam_api") {
        "Steamworks DLL; games ship it next to the executable. The game files may be incomplete".into()
    } else if starts("physx") {
        "NVIDIA PhysX runtime: run the PhysX system software installer in this app's prefix".into()
    } else {
        "not in the program directory, the prefix, or the runtime's built-in DLLs. It may ship with an installer or redistributable".into()
    }
}

fn win_arch_dir(arch: Arch) -> &'static str {
    match arch {
        Arch::X86 => "x86",
        Arch::Arm64 => "arm64",
        _ => "x86-64",
    }
}

const MAX_SCANNED: usize = 64;

/// Wine marks its own PE modules with "Wine builtin DLL" in the DOS stub (offset 0x40).
pub fn is_wine_builtin(path: &Path) -> bool {
    let Ok(f) = std::fs::File::open(path) else { return false };
    let mut b = [0u8; 16];
    winbridge_pe::Source::read_at(&f, 0x40, &mut b).is_ok_and(|n| n == 16) && &b == b"Wine builtin DLL"
}

/// Resolve the program's imports, and those of DLLs found in its directory (breadth-first, capped).
pub fn resolve(pe: &PeInfo, exe: &Path, runtime: Option<&Runtime>, wineprefix: Option<&Path>) -> Vec<Dep> {
    let app_dir = exe.parent().unwrap_or(Path::new("/"));
    let arch_dir = win_arch_dir(pe.arch);
    let builtin = runtime.and_then(|r| r.builtin_dir(arch_dir));
    // In a 64-bit prefix, 32-bit system DLLs live in syswow64.
    let sysdir = wineprefix.map(|p| {
        let win = p.join("drive_c/windows");
        if pe.arch == Arch::X86 && win.join("syswow64").is_dir() { win.join("syswow64") } else { win.join("system32") }
    });
    let exe_name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();

    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut queue: VecDeque<(String, Vec<String>)> = VecDeque::new();
    queue.push_back((exe_name, pe.imports.iter().chain(&pe.delay_imports).cloned().collect()));
    let mut scanned = 0;
    while let Some((who, imports)) = queue.pop_front() {
        for name in imports {
            if !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            // Follow the dependencies of DLLs that are not Wine's own: the program's
            // DLLs and native redistributables installed into the prefix.
            let mut follow = |p: &Path| {
                if scanned < MAX_SCANNED && !is_wine_builtin(p) {
                    scanned += 1;
                    if let Ok(f) = std::fs::File::open(p) {
                        if let Ok(sub) = winbridge_pe::parse(&f) {
                            queue.push_back((name.clone(), sub.imports.into_iter().chain(sub.delay_imports).collect()));
                        }
                    }
                }
            };
            let (status, path) = if let Some(p) = find_ci(app_dir, &name) {
                follow(&p);
                (DepStatus::AppDir, Some(p))
            } else if let Some(p) = builtin.and_then(|d| find_ci(d, &name)) {
                (DepStatus::Builtin, Some(p))
            } else if let Some(p) = sysdir.as_deref().and_then(|d| find_ci(d, &name)) {
                follow(&p);
                (DepStatus::Prefix, Some(p))
            } else if lower.starts_with("api-ms-win-") || lower.starts_with("ext-ms-") {
                (DepStatus::ApiSet, None)
            } else {
                (DepStatus::Missing, None)
            };
            let hint = (status == DepStatus::Missing).then(|| missing_hint(&name));
            out.push(Dep { name, status, path, needed_by: who.clone(), hint });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_cover_common_redistributables() {
        assert!(missing_hint("MSVCR120.dll").contains("Visual C++"));
        assert!(missing_hint("d3dx9_43.dll").contains("DirectX"));
        assert!(missing_hint("mscoree.dll").contains(".NET"));
        assert!(missing_hint("foo.dll").contains("not in the program directory"));
    }

    #[test]
    fn resolves_against_system_wine() {
        let Some(rt) = crate::runtime::discover(&crate::paths::Paths::detect()).into_iter().find(|r| r.id == "wine-system") else {
            return;
        };
        let exe = Path::new("/usr/lib/wine/x86_64-windows/notepad.exe");
        let Ok(FileKind::Pe(pe)) = classify(exe) else { return };
        let deps = resolve(&pe, exe, Some(&rt), None);
        assert!(!deps.is_empty());
        // Every notepad import ships with Wine itself (found as app-dir because notepad lives there).
        assert!(deps.iter().all(|d| d.status != DepStatus::Missing), "{deps:?}");
    }

    #[test]
    fn follows_native_dlls_but_not_wine_builtins() {
        assert!(is_wine_builtin(Path::new("/usr/lib/wine/x86_64-windows/kernelbase.dll")) || !Path::new("/usr/lib/wine").exists());
        // A program whose directory holds a non-Wine DLL importing a DLL nobody has.
        let dir = std::env::temp_dir().join(format!("wb-deps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mk = |imports: &[&str]| crate::analyze::tests::pe_with_imports(imports);
        std::fs::write(dir.join("app.exe"), mk(&["helper.dll"])).unwrap();
        std::fs::write(dir.join("helper.dll"), mk(&["missing_dep.dll"])).unwrap();
        let exe = dir.join("app.exe");
        let FileKind::Pe(pe) = classify(&exe).unwrap() else { panic!() };
        let deps = resolve(&pe, &exe, None, None);
        std::fs::remove_dir_all(&dir).unwrap();
        let miss = deps.iter().find(|d| d.name == "missing_dep.dll").expect("transitive dependency found");
        assert_eq!(miss.status, DepStatus::Missing);
        assert_eq!(miss.needed_by, "helper.dll");
    }

    /// A FIFO named like an imported DLL (archives can carry one) must not hang `inspect`.
    #[test]
    fn fifo_named_like_a_dll_does_not_hang() {
        use std::os::unix::ffi::OsStrExt;
        let dir = std::env::temp_dir().join(format!("wb-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("app.exe");
        std::fs::write(&exe, pe_with_imports(&["helper.dll"])).unwrap();
        let fifo = dir.join("helper.dll");
        let c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: c is a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let FileKind::Pe(pe) = classify(&exe).unwrap() else { panic!() };
        let (tx, rx) = std::sync::mpsc::channel();
        let e = exe.clone();
        std::thread::spawn(move || {
            let _ = tx.send(resolve(&pe, &e, None, None));
        });
        let deps = rx.recv_timeout(std::time::Duration::from_secs(5));
        if deps.is_err() {
            // Release the reader stuck in open() before cleaning up.
            let _ = std::fs::OpenOptions::new().write(true).open(&fifo);
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let deps = deps.expect("resolve() blocked opening a FIFO");
        assert_eq!(deps[0].status, DepStatus::Missing);
    }

    /// Minimal PE32+ image importing `imports` (same layout as winbridge-pe's test builder).
    pub(crate) fn pe_with_imports(imports: &[&str]) -> Vec<u8> {
        let (e_lfanew, opt_size, headers, sec_rva, sec_raw) = (0x80usize, 240usize, 0x200usize, 0x1000u32, 0x200u32);
        let mut idata = vec![0u8; (imports.len() + 1) * 20];
        for (i, name) in imports.iter().enumerate() {
            let name_rva = sec_rva + idata.len() as u32;
            idata[i * 20 + 12..i * 20 + 16].copy_from_slice(&name_rva.to_le_bytes());
            idata.extend_from_slice(name.as_bytes());
            idata.push(0);
        }
        let raw_size = idata.len().div_ceil(0x200) * 0x200;
        idata.resize(raw_size, 0);
        let mut f = vec![0u8; headers];
        f[0..2].copy_from_slice(b"MZ");
        f[0x3c..0x40].copy_from_slice(&(e_lfanew as u32).to_le_bytes());
        let c = e_lfanew;
        f[c..c + 4].copy_from_slice(b"PE\0\0");
        f[c + 4..c + 6].copy_from_slice(&0x8664u16.to_le_bytes());
        f[c + 6..c + 8].copy_from_slice(&1u16.to_le_bytes());
        f[c + 20..c + 22].copy_from_slice(&(opt_size as u16).to_le_bytes());
        f[c + 22..c + 24].copy_from_slice(&0x0002u16.to_le_bytes());
        let o = c + 24;
        f[o..o + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        f[o + 60..o + 64].copy_from_slice(&(headers as u32).to_le_bytes());
        f[o + 68..o + 70].copy_from_slice(&3u16.to_le_bytes());
        f[o + 108..o + 112].copy_from_slice(&16u32.to_le_bytes());
        f[o + 112 + 8..o + 112 + 12].copy_from_slice(&sec_rva.to_le_bytes());
        let s = o + opt_size;
        f[s..s + 6].copy_from_slice(b".idata");
        f[s + 8..s + 12].copy_from_slice(&(raw_size as u32).to_le_bytes());
        f[s + 12..s + 16].copy_from_slice(&sec_rva.to_le_bytes());
        f[s + 16..s + 20].copy_from_slice(&(raw_size as u32).to_le_bytes());
        f[s + 20..s + 24].copy_from_slice(&sec_raw.to_le_bytes());
        f.extend_from_slice(&idata);
        f
    }

    #[test]
    fn classify_types() {
        assert!(matches!(classify(Path::new("/bin/sh")).unwrap(), FileKind::Other));
    }
}
