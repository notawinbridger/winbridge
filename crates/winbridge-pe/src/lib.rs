//! Defensive Portable Executable (PE/COFF) parser.
//!
//! Input is treated as hostile: every offset is bounds-checked, every loop is
//! capped, and nothing is read that the headers do not point at. The parser
//! reads through [`Source`], so large installers are never loaded whole.
//!
//! Reference: Microsoft "PE Format" specification (learn.microsoft.com,
//! windows/win32/debug/pe-format).

use serde::Serialize;
use std::fmt;
use std::io;

/// Random-access byte source (a file or an in-memory buffer).
pub trait Source {
    fn size(&self) -> u64;
    /// Read up to `buf.len()` bytes at `off`. Returns bytes read (0 at EOF).
    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize>;
}

impl Source for [u8] {
    fn size(&self) -> u64 {
        self.len() as u64
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        let Ok(off) = usize::try_from(off) else { return Ok(0) };
        if off >= self.len() {
            return Ok(0);
        }
        let n = buf.len().min(self.len() - off);
        buf[..n].copy_from_slice(&self[off..off + n]);
        Ok(n)
    }
}

impl Source for std::fs::File {
    fn size(&self) -> u64 {
        self.metadata().map(|m| m.len()).unwrap_or(0)
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(self, buf, off)
    }
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// No `MZ` signature: not a DOS/Windows executable at all.
    NotMz,
    /// `MZ` present but no valid `PE\0\0` header: a 16-bit DOS (or NE/LE) program.
    NotPe,
    /// Headers point outside the file or contain impossible values.
    Malformed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::NotMz => f.write_str("not a Windows executable (no MZ signature)"),
            Error::NotPe => f.write_str("MZ executable without a PE header (16-bit DOS/NE/LE program)"),
            Error::Malformed(m) => write!(f, "malformed PE file: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn malformed<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error::Malformed(msg.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Arch {
    X86,
    X86_64,
    Arm64,
    /// ARM64X hybrid image (contains both ARM64 and ARM64EC/x64 code).
    Arm64X,
    Arm32,
    Ia64,
    Unknown,
}

impl Arch {
    fn from_machine(m: u16) -> Arch {
        match m {
            0x014c => Arch::X86,
            0x8664 => Arch::X86_64,
            0xaa64 => Arch::Arm64,
            0xa64e => Arch::Arm64X,
            0x01c0 | 0x01c2 | 0x01c4 => Arch::Arm32,
            0x0200 => Arch::Ia64,
            _ => Arch::Unknown,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Arch::X86 => "x86",
            Arch::X86_64 => "x86-64",
            Arch::Arm64 => "arm64",
            Arch::Arm64X => "arm64x",
            Arch::Arm32 => "arm32",
            Arch::Ia64 => "ia64",
            Arch::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Subsystem {
    Native,
    WindowsGui,
    WindowsConsole,
    Posix,
    WindowsCeGui,
    EfiApplication,
    EfiBootDriver,
    EfiRuntimeDriver,
    Xbox,
    BootApplication,
    Unknown,
}

impl Subsystem {
    fn from_raw(v: u16) -> Subsystem {
        match v {
            1 => Subsystem::Native,
            2 => Subsystem::WindowsGui,
            3 => Subsystem::WindowsConsole,
            7 => Subsystem::Posix,
            9 => Subsystem::WindowsCeGui,
            10 => Subsystem::EfiApplication,
            11 => Subsystem::EfiBootDriver,
            12 => Subsystem::EfiRuntimeDriver,
            14 => Subsystem::Xbox,
            16 => Subsystem::BootApplication,
            _ => Subsystem::Unknown,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Subsystem::Native => "native",
            Subsystem::WindowsGui => "windows-gui",
            Subsystem::WindowsConsole => "windows-console",
            Subsystem::Posix => "posix",
            Subsystem::WindowsCeGui => "windows-ce-gui",
            Subsystem::EfiApplication => "efi-application",
            Subsystem::EfiBootDriver => "efi-boot-driver",
            Subsystem::EfiRuntimeDriver => "efi-runtime-driver",
            Subsystem::Xbox => "xbox",
            Subsystem::BootApplication => "boot-application",
            Subsystem::Unknown => "unknown",
        }
    }
    /// True for subsystems a Windows user-mode runtime (Wine/Proton) can run.
    pub fn is_user_mode(self) -> bool {
        matches!(self, Subsystem::WindowsGui | Subsystem::WindowsConsole | Subsystem::WindowsCeGui)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Installer {
    Nsis,
    InnoSetup,
    WixBurn,
    InstallShield,
    SevenZipSfx,
}

impl Installer {
    pub fn as_str(self) -> &'static str {
        match self {
            Installer::Nsis => "NSIS",
            Installer::InnoSetup => "Inno Setup",
            Installer::WixBurn => "WiX Burn bundle",
            Installer::InstallShield => "InstallShield",
            Installer::SevenZipSfx => "7-Zip self-extractor",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Section {
    pub name: String,
    pub virtual_address: u32,
    pub virtual_size: u32,
    pub raw_offset: u32,
    pub raw_size: u32,
    pub characteristics: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PeInfo {
    pub arch: Arch,
    pub machine: u16,
    /// 32 for PE32, 64 for PE32+.
    pub bits: u8,
    pub subsystem: Subsystem,
    pub subsystem_version: (u16, u16),
    pub is_dll: bool,
    pub large_address_aware: bool,
    pub characteristics: u16,
    pub dll_characteristics: u16,
    pub timestamp: u32,
    pub entry_point: u32,
    pub image_base: u64,
    pub sections: Vec<Section>,
    /// DLLs from the import directory, in file order, as written (case kept).
    pub imports: Vec<String>,
    /// DLLs from the delay-load import directory.
    pub delay_imports: Vec<String>,
    /// Has a CLR (.NET) header.
    pub is_dotnet: bool,
    /// Data appended after the last section (installers keep payloads here).
    pub overlay_offset: Option<u64>,
    pub overlay_size: u64,
    pub installer: Option<Installer>,
    /// The embedded manifest asks for `requireAdministrator`.
    pub requires_admin: bool,
    pub size_of_headers: u32,
    /// RVA of the resource directory (0 = none).
    pub resource_rva: u32,
}

const MAX_SECTIONS: u16 = 96; // PE loader limit
const MAX_IMPORTS: usize = 4096;
const MAX_NAME: usize = 256;
/// How much of the file head is scanned for installer/manifest markers.
const SCAN_HEAD: u64 = 4 * 1024 * 1024;
const SCAN_OVERLAY: u64 = 64 * 1024;

const DIR_IMPORT: usize = 1;
const DIR_DELAY_IMPORT: usize = 13;
const DIR_CLR: usize = 14;

struct Reader<'a, S: Source + ?Sized> {
    src: &'a S,
    size: u64,
}

impl<'a, S: Source + ?Sized> Reader<'a, S> {
    fn bytes(&self, off: u64, len: usize, what: &str) -> Result<Vec<u8>> {
        let end = off.checked_add(len as u64);
        if end.is_none_or(|e| e > self.size) {
            return malformed(format!("{what} at offset {off:#x} (+{len}) is past end of file ({} bytes)", self.size));
        }
        let mut buf = vec![0u8; len];
        let mut done = 0;
        while done < len {
            let n = self.src.read_at(off + done as u64, &mut buf[done..])?;
            if n == 0 {
                return malformed(format!("{what}: unexpected end of file"));
            }
            done += n;
        }
        Ok(buf)
    }

    /// Read at most `len` bytes (fewer near EOF).
    fn up_to(&self, off: u64, len: u64) -> Result<Vec<u8>> {
        if off >= self.size {
            return Ok(Vec::new());
        }
        let len = len.min(self.size - off) as usize;
        self.bytes(off, len, "scan window")
    }

    fn cstr(&self, off: u64) -> Result<String> {
        let raw = self.up_to(off, MAX_NAME as u64)?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        let s = &raw[..end];
        if s.is_empty() || !s.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
            return malformed(format!("invalid DLL name string at {off:#x}"));
        }
        Ok(String::from_utf8_lossy(s).into_owned())
    }
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Quick check without full parsing: does the source start with `MZ`?
pub fn has_mz<S: Source + ?Sized>(src: &S) -> bool {
    let mut b = [0u8; 2];
    matches!(src.read_at(0, &mut b), Ok(2)) && &b == b"MZ"
}

pub fn parse<S: Source + ?Sized>(src: &S) -> Result<PeInfo> {
    let r = Reader { src, size: src.size() };
    if r.size < 64 || !has_mz(src) {
        return Err(Error::NotMz);
    }
    let dos = r.bytes(0, 64, "DOS header")?;
    let e_lfanew = u32_at(&dos, 0x3c) as u64;
    if e_lfanew < 4 || e_lfanew.saturating_add(24) > r.size {
        return Err(Error::NotPe);
    }
    let coff = r.bytes(e_lfanew, 24, "PE header")?;
    if &coff[0..4] != b"PE\0\0" {
        return Err(Error::NotPe);
    }
    let machine = u16_at(&coff, 4);
    let nsections = u16_at(&coff, 6);
    let timestamp = u32_at(&coff, 8);
    let opt_size = u16_at(&coff, 20) as usize;
    let characteristics = u16_at(&coff, 22);
    if nsections > MAX_SECTIONS {
        return malformed(format!("{nsections} sections (limit {MAX_SECTIONS})"));
    }
    if opt_size < 2 {
        return malformed("no optional header (object file, not an image)");
    }
    let opt_off = e_lfanew + 24;
    let opt = r.bytes(opt_off, opt_size, "optional header")?;
    let magic = u16_at(&opt, 0);
    let (bits, dirs_at, count_at) = match magic {
        0x10b => (32u8, 96usize, 92usize),
        0x20b => (64u8, 112, 108),
        _ => return malformed(format!("unknown optional header magic {magic:#x}")),
    };
    if opt.len() < dirs_at {
        return malformed("optional header too small");
    }
    let entry_point = u32_at(&opt, 16);
    let image_base = if bits == 64 { u64_at(&opt, 24) } else { u32_at(&opt, 28) as u64 };
    let size_of_headers = u32_at(&opt, 60) as u64;
    let subsystem_version = (u16_at(&opt, 48), u16_at(&opt, 50));
    let subsystem = Subsystem::from_raw(u16_at(&opt, 68));
    let dll_characteristics = u16_at(&opt, 70);
    let ndirs = (u32_at(&opt, count_at) as usize).min(16).min((opt.len() - dirs_at) / 8);
    let dir = |i: usize| -> (u32, u32) {
        if i < ndirs {
            (u32_at(&opt, dirs_at + i * 8), u32_at(&opt, dirs_at + i * 8 + 4))
        } else {
            (0, 0)
        }
    };

    let sec_off = opt_off + opt_size as u64;
    let sec_raw = r.bytes(sec_off, nsections as usize * 40, "section table")?;
    let sections: Vec<Section> = sec_raw
        .as_chunks::<40>().0.iter()
        .map(|s| {
            let name_end = s[..8].iter().position(|&b| b == 0).unwrap_or(8);
            Section {
                name: String::from_utf8_lossy(&s[..name_end]).into_owned(),
                virtual_size: u32_at(s, 8),
                virtual_address: u32_at(s, 12),
                raw_size: u32_at(s, 16),
                raw_offset: u32_at(s, 20),
                characteristics: u32_at(s, 36),
            }
        })
        .collect();

    let rva_to_off = |rva: u32| rva_to_offset(&sections, size_of_headers, rva);

    let mut imports = Vec::new();
    let (imp_rva, _) = dir(DIR_IMPORT);
    if imp_rva != 0 {
        let base = rva_to_off(imp_rva).ok_or_else(|| Error::Malformed("import directory outside any section".into()))?;
        for i in 0..MAX_IMPORTS {
            let d = r.bytes(base + i as u64 * 20, 20, "import descriptor")?;
            if d.iter().all(|&b| b == 0) {
                break;
            }
            let name_rva = u32_at(&d, 12);
            let off = rva_to_off(name_rva).ok_or_else(|| Error::Malformed(format!("import name RVA {name_rva:#x} unmapped")))?;
            imports.push(r.cstr(off)?);
        }
    }

    let mut delay_imports = Vec::new();
    let (dimp_rva, _) = dir(DIR_DELAY_IMPORT);
    if dimp_rva != 0 {
        if let Some(base) = rva_to_off(dimp_rva) {
            for i in 0..MAX_IMPORTS {
                let d = r.bytes(base + i as u64 * 32, 32, "delay import descriptor")?;
                if d.iter().all(|&b| b == 0) {
                    break;
                }
                let attrs = u32_at(&d, 0);
                let mut name = u32_at(&d, 4) as u64;
                // Pre-VC7 images store virtual addresses instead of RVAs (attribute bit 0 clear).
                if attrs & 1 == 0 && bits == 32 {
                    name = name.wrapping_sub(image_base);
                }
                let Ok(name) = u32::try_from(name) else { break };
                match rva_to_off(name).map(|o| r.cstr(o)) {
                    Some(Ok(n)) => delay_imports.push(n),
                    _ => break, // tolerate a damaged delay table; it is optional data
                }
            }
        }
    }

    let is_dotnet = dir(DIR_CLR).0 != 0;

    let image_end = sections
        .iter()
        .filter(|s| s.raw_size > 0)
        .map(|s| s.raw_offset as u64 + s.raw_size as u64)
        .max()
        .unwrap_or(size_of_headers);
    // The certificate table (dir 4) holds a *file offset* and usually sits at the
    // very end; it is not installer payload.
    let (cert_off, cert_len) = dir(4);
    let mut data_end = r.size;
    if cert_off != 0 && cert_off as u64 >= image_end && cert_off as u64 + cert_len as u64 == r.size {
        data_end = cert_off as u64;
    }
    let (overlay_offset, overlay_size) =
        if data_end > image_end { (Some(image_end), data_end - image_end) } else { (None, 0) };

    let head = r.up_to(0, SCAN_HEAD)?;
    let tail = match overlay_offset {
        Some(o) => r.up_to(o, SCAN_OVERLAY)?,
        None => Vec::new(),
    };
    let has_section = |n: &str| sections.iter().any(|s| s.name == n);
    let installer = if has_section(".ndata") || contains(&tail, b"NullsoftInst") {
        Some(Installer::Nsis)
    } else if has_section(".wixburn") {
        Some(Installer::WixBurn)
    } else if contains(&head, b"Inno Setup Setup Data") || contains(&tail, b"Inno Setup") || contains(&tail, b"zlb\x1a") {
        Some(Installer::InnoSetup)
    } else if contains(&head, b"InstallShield") {
        Some(Installer::InstallShield)
    } else if tail.starts_with(b"7z\xBC\xAF\x27\x1C") || tail.starts_with(b";!@Install@!UTF-8!") {
        Some(Installer::SevenZipSfx)
    } else {
        None
    };
    let requires_admin = contains(&head, b"requireAdministrator");

    Ok(PeInfo {
        arch: Arch::from_machine(machine),
        machine,
        bits,
        subsystem,
        subsystem_version,
        is_dll: characteristics & 0x2000 != 0,
        large_address_aware: characteristics & 0x0020 != 0,
        characteristics,
        dll_characteristics,
        timestamp,
        entry_point,
        image_base,
        sections,
        imports,
        delay_imports,
        is_dotnet,
        overlay_offset,
        overlay_size,
        installer,
        requires_admin,
        size_of_headers: size_of_headers as u32,
        resource_rva: dir(DIR_RESOURCE).0,
    })
}

const DIR_RESOURCE: usize = 2;
const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const MAX_RES_ENTRIES: usize = 4096;
const MAX_ICON_BYTES: u32 = 16 * 1024 * 1024;

fn rva_to_offset(sections: &[Section], size_of_headers: u64, rva: u32) -> Option<u64> {
    if (rva as u64) < size_of_headers {
        return Some(rva as u64);
    }
    sections.iter().find_map(|s| {
        let span = s.virtual_size.max(s.raw_size);
        let rel = rva.checked_sub(s.virtual_address)?;
        (rel < span && rel < s.raw_size).then(|| s.raw_offset as u64 + rel as u64)
    })
}

impl PeInfo {
    pub fn rva_to_offset(&self, rva: u32) -> Option<u64> {
        rva_to_offset(&self.sections, self.size_of_headers as u64, rva)
    }
}

/// Entries of one IMAGE_RESOURCE_DIRECTORY: (name-or-id, offset field).
fn res_entries<S: Source + ?Sized>(r: &Reader<S>, base: u64, rel: u32) -> Result<Vec<(u32, u32)>> {
    let hdr = r.bytes(base + rel as u64, 16, "resource directory")?;
    let n = (u16_at(&hdr, 12) as usize + u16_at(&hdr, 14) as usize).min(MAX_RES_ENTRIES);
    let raw = r.bytes(base + rel as u64 + 16, n * 8, "resource entries")?;
    Ok(raw.as_chunks::<8>().0.iter().map(|e| (u32_at(e, 0), u32_at(e, 4))).collect())
}

/// Follow the first entry of each subdirectory down to a data entry; returns (data RVA, size).
fn res_leaf<S: Source + ?Sized>(r: &Reader<S>, base: u64, mut field: u32) -> Result<Option<(u32, u32)>> {
    for _ in 0..4 {
        if field & 0x8000_0000 == 0 {
            let d = r.bytes(base + field as u64, 8, "resource data entry")?;
            return Ok(Some((u32_at(&d, 0), u32_at(&d, 4))));
        }
        match res_entries(r, base, field & 0x7fff_ffff)?.first() {
            Some(&(_, f)) => field = f,
            None => return Ok(None),
        }
    }
    malformed("resource tree too deep")
}

/// Extract the first icon group as a complete `.ico` file, if the program has one.
pub fn extract_icon<S: Source + ?Sized>(src: &S, pe: &PeInfo) -> Result<Option<Vec<u8>>> {
    let r = Reader { src, size: src.size() };
    if pe.resource_rva == 0 {
        return Ok(None);
    }
    let Some(base) = pe.rva_to_offset(pe.resource_rva) else { return Ok(None) };
    let root = res_entries(&r, base, 0)?;
    let subdir = |ty: u32| root.iter().find(|(id, f)| *id == ty && f & 0x8000_0000 != 0).map(|&(_, f)| f & 0x7fff_ffff);
    let (Some(groups), Some(icons)) = (subdir(RT_GROUP_ICON), subdir(RT_ICON)) else { return Ok(None) };
    let Some(&(_, gfield)) = res_entries(&r, base, groups)?.first() else { return Ok(None) };
    let Some((grva, gsize)) = res_leaf(&r, base, gfield)? else { return Ok(None) };
    let goff = pe.rva_to_offset(grva).ok_or_else(|| Error::Malformed("icon group outside sections".into()))?;
    let group = r.bytes(goff, gsize.min(64 * 1024) as usize, "icon group")?;
    if group.len() < 6 {
        return malformed("icon group too short");
    }
    let count = (u16_at(&group, 4) as usize).min((group.len() - 6) / 14);
    let icon_entries = res_entries(&r, base, icons)?;
    let mut images: Vec<([u8; 12], Vec<u8>)> = Vec::new();
    let mut total: u32 = 0;
    for i in 0..count {
        let e = &group[6 + i * 14..6 + i * 14 + 14];
        let id = u16_at(e, 12) as u32;
        let Some(&(_, f)) = icon_entries.iter().find(|(n, _)| *n == id) else { continue };
        let Some((rva, size)) = res_leaf(&r, base, f)? else { continue };
        if size == 0 || size > MAX_ICON_BYTES || total.saturating_add(size) > MAX_ICON_BYTES {
            continue;
        }
        total += size;
        let Some(off) = pe.rva_to_offset(rva) else { continue };
        let mut head = [0u8; 12];
        head.copy_from_slice(&e[..12]);
        images.push((head, r.bytes(off, size as usize, "icon image")?));
    }
    if images.is_empty() {
        return Ok(None);
    }
    // ICO: ICONDIR, then 16-byte entries (GRPICONDIRENTRY's first 12 bytes + file offset), then images.
    let mut ico = vec![0, 0, 1, 0];
    ico.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (head, data) in &images {
        ico.extend_from_slice(&head[..8]);
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in &images {
        ico.extend_from_slice(data);
    }
    Ok(Some(ico))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_icon_from_wine_notepad() {
        let path = "/usr/lib/wine/x86_64-windows/notepad.exe";
        let Ok(f) = std::fs::File::open(path) else { return };
        let pe = parse(&f).unwrap();
        let ico = extract_icon(&f, &pe).unwrap().expect("notepad has an icon");
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        let n = u16_at(&ico, 4) as usize;
        assert!(n >= 1);
        // Every entry's data range lies inside the file.
        for i in 0..n {
            let e = 6 + i * 16;
            let (size, off) = (u32_at(&ico, e + 8) as usize, u32_at(&ico, e + 12) as usize);
            assert!(off + size <= ico.len());
        }
        // Corrupt the resource area deterministically: must never panic.
        let bytes = std::fs::read(path).unwrap();
        let start = pe.rva_to_offset(pe.resource_rva).unwrap() as usize;
        let mut x: u64 = 0x9e3779b97f4a7c15;
        for _ in 0..3000 {
            let mut b = bytes.clone();
            for _ in 0..8 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let i = start + (x as usize % (b.len() - start).min(4096));
                b[i] = (x >> 32) as u8;
            }
            let _ = extract_icon(&b[..], &pe);
        }
        // A program without resources yields None, not an error.
        let plain = build_pe(0x8664, true, false, &[], b"");
        assert!(extract_icon(&plain[..], &parse(&plain[..]).unwrap()).unwrap().is_none());
    }

    /// Build a minimal but valid PE image: one `.idata` section importing the given DLLs.
    pub(crate) fn build_pe(machine: u16, pe32plus: bool, dll: bool, imports: &[&str], overlay: &[u8]) -> Vec<u8> {
        let e_lfanew = 0x80usize;
        let opt_size = if pe32plus { 240 } else { 224 };
        let sec_table = e_lfanew + 24 + opt_size;
        let headers = 0x200usize;
        let sec_rva = 0x1000u32;
        let sec_raw = 0x200u32;

        // .idata contents: descriptors, then names.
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
        f[c + 4..c + 6].copy_from_slice(&machine.to_le_bytes());
        f[c + 6..c + 8].copy_from_slice(&1u16.to_le_bytes());
        f[c + 20..c + 22].copy_from_slice(&(opt_size as u16).to_le_bytes());
        let ch: u16 = 0x0002 | if dll { 0x2000 } else { 0 };
        f[c + 22..c + 24].copy_from_slice(&ch.to_le_bytes());
        let o = c + 24;
        f[o..o + 2].copy_from_slice(&(if pe32plus { 0x20bu16 } else { 0x10b }).to_le_bytes());
        f[o + 60..o + 64].copy_from_slice(&(headers as u32).to_le_bytes());
        f[o + 68..o + 70].copy_from_slice(&3u16.to_le_bytes()); // console
        let (dirs, count) = if pe32plus { (112, 108) } else { (96, 92) };
        f[o + count..o + count + 4].copy_from_slice(&16u32.to_le_bytes());
        let d = o + dirs + DIR_IMPORT * 8;
        f[d..d + 4].copy_from_slice(&sec_rva.to_le_bytes());
        let s = sec_table;
        f[s..s + 6].copy_from_slice(b".idata");
        f[s + 8..s + 12].copy_from_slice(&(raw_size as u32).to_le_bytes());
        f[s + 12..s + 16].copy_from_slice(&sec_rva.to_le_bytes());
        f[s + 16..s + 20].copy_from_slice(&(raw_size as u32).to_le_bytes());
        f[s + 20..s + 24].copy_from_slice(&sec_raw.to_le_bytes());
        f.extend_from_slice(&idata);
        f.extend_from_slice(overlay);
        f
    }

    #[test]
    fn parses_pe32plus_console_exe() {
        let f = build_pe(0x8664, true, false, &["KERNEL32.dll", "msvcp140.dll"], b"");
        let pe = parse(&f[..]).unwrap();
        assert_eq!(pe.arch, Arch::X86_64);
        assert_eq!(pe.bits, 64);
        assert_eq!(pe.subsystem, Subsystem::WindowsConsole);
        assert!(!pe.is_dll);
        assert_eq!(pe.imports, vec!["KERNEL32.dll", "msvcp140.dll"]);
        assert_eq!(pe.overlay_offset, None);
        assert_eq!(pe.installer, None);
    }

    #[test]
    fn parses_pe32_dll_and_arm64() {
        let pe = parse(&build_pe(0x014c, false, true, &["user32.dll"], b"")[..]).unwrap();
        assert_eq!((pe.arch, pe.bits, pe.is_dll), (Arch::X86, 32, true));
        let pe = parse(&build_pe(0xaa64, true, false, &[], b"")[..]).unwrap();
        assert_eq!(pe.arch, Arch::Arm64);
        assert!(pe.imports.is_empty());
    }

    #[test]
    fn detects_overlay_installers() {
        let pe = parse(&build_pe(0x014c, false, false, &[], b"\xEF\xBE\xAD\xDENullsoftInst....")[..]).unwrap();
        assert_eq!(pe.installer, Some(Installer::Nsis));
        assert_eq!(pe.overlay_size, 20);
        let pe = parse(&build_pe(0x014c, false, false, &[], b"7z\xBC\xAF\x27\x1C\0\x04")[..]).unwrap();
        assert_eq!(pe.installer, Some(Installer::SevenZipSfx));
    }

    #[test]
    fn rejects_non_pe() {
        assert!(matches!(parse(&b"\x7fELF"[..]), Err(Error::NotMz)));
        let mut dos = [0u8; 128];
        dos[0..2].copy_from_slice(b"MZ");
        assert!(matches!(parse(&dos[..]), Err(Error::NotPe)));
    }

    #[test]
    fn hostile_headers_never_panic() {
        let good = build_pe(0x8664, true, false, &["a.dll", "b.dll"], b"tail");
        // Truncate at every length and flip every byte of the headers: must return Ok or Err, never panic.
        for len in 0..good.len() {
            let _ = parse(&good[..len]);
        }
        for i in 0..0x400.min(good.len()) {
            for v in [0x00u8, 0xff, 0x7f, 0x80] {
                let mut f = good.clone();
                f[i] = v;
                let _ = parse(&f[..]);
            }
        }
    }

    /// Random byte mutations of real Wine PE files (headers, tables, resources): never panic.
    #[test]
    fn mutated_wine_binaries_never_panic() {
        let mut files: Vec<std::path::PathBuf> = ["/usr/lib/wine/x86_64-windows", "/usr/lib/wine/i386-windows"]
            .iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flat_map(|rd| rd.flatten().map(|e| e.path()))
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() < 512 * 1024))
            .collect();
        files.sort();
        let step = (files.len() / 24).max(1);
        let iters: usize = std::env::var("WB_FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
        let mut x: u64 = 0x2545f4914f6cdd1d;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for path in files.iter().step_by(step) {
            let good = std::fs::read(path).unwrap();
            for _ in 0..iters {
                let mut b = good.clone();
                for _ in 0..1 + rnd() % 16 {
                    // Half the mutations hit the first 4 KiB (headers, section table).
                    let r = rnd();
                    let span = if r & 1 == 0 { b.len().min(4096) } else { b.len() };
                    let i = (r >> 1) as usize % span;
                    b[i] = (rnd() >> 24) as u8;
                }
                if rnd() % 8 == 0 {
                    b.truncate(rnd() as usize % b.len());
                }
                if let Ok(pe) = parse(&b[..]) {
                    let _ = extract_icon(&b[..], &pe);
                }
            }
        }
    }

    #[test]
    fn real_wine_binaries_if_present() {
        for (path, arch) in [
            ("/usr/lib/wine/x86_64-windows/notepad.exe", Arch::X86_64),
            ("/usr/lib/wine/i386-windows/notepad.exe", Arch::X86),
        ] {
            let Ok(f) = std::fs::File::open(path) else { continue };
            let pe = parse(&f).unwrap();
            assert_eq!(pe.arch, arch, "{path}");
            assert_eq!(pe.subsystem, Subsystem::WindowsGui);
            assert!(pe.imports.iter().any(|d| d.eq_ignore_ascii_case("user32.dll")), "{path}: {:?}", pe.imports);
        }
    }
}
