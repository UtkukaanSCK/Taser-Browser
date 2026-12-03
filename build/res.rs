//! Compiled resource files (.res) written by hand, shared by the build
//! scripts of `taser` (build.rs) and `taser-setup` (installer/build.rs):
//! link.exe takes a .res as an input, so no resource compiler is needed.
//! Also the check both exes share: a release build links the C runtime in.

const RT_ICON: u16 = 3;
const RT_VERSION: u16 = 16;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;

/// What Explorer's Properties > Details shows for the exe (RT_VERSION).
pub struct Version<'a> {
    /// "Taser" or "Taser Setup".
    pub description: &'a str,
    /// The exe's file name, e.g. "taser.exe".
    pub file_name: &'a str,
    /// The package version, e.g. "0.3.0" (a "-beta" suffix is kept in the
    /// strings and dropped from the numbers).
    pub version: &'a str,
    /// The LICENSE's copyright line.
    pub copyright: &'a str,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// ICO file → .res: one RT_ICON per image (ids 1..n) and an RT_GROUP_ICON
/// (id 1) whose directory points at them by id instead of by file offset.
/// With `manifest`, also an RT_MANIFEST (id 1) holding it; then the
/// RT_VERSION (id 1) for `version`.
pub fn to_res(ico: &[u8], manifest: Option<&str>, version: &Version) -> Result<Vec<u8>, String> {
    if u16_at(ico, 0) != Some(0) || u16_at(ico, 2) != Some(1) {
        return Err("not an icon file".into());
    }
    let count = u16_at(ico, 4).ok_or("truncated")?;
    if count == 0 {
        return Err("no images".into());
    }
    let mut res = Vec::new();
    entry(&mut res, 0, 0, 0, &[]); // the empty entry every .res starts with
    let mut group = Vec::new();
    group.extend_from_slice(&[0, 0, 1, 0]);
    group.extend_from_slice(&count.to_le_bytes());
    for i in 0..count {
        let at = 6 + 16 * usize::from(i);
        let dir = ico.get(at..at + 16).ok_or("truncated directory")?;
        let size = u32_at(dir, 8).ok_or("truncated")? as usize;
        let offset = u32_at(dir, 12).ok_or("truncated")? as usize;
        let image = ico.get(offset..offset.checked_add(size).ok_or("bad size")?).ok_or("image past end of file")?;
        let id = i + 1;
        entry(&mut res, RT_ICON, id, 0x1010, image);
        group.extend_from_slice(&dir[..12]); // w, h, colors, reserved, planes, bpp, bytes
        group.extend_from_slice(&id.to_le_bytes());
    }
    entry(&mut res, RT_GROUP_ICON, 1, 0x1030, &group);
    if let Some(manifest) = manifest {
        entry(&mut res, RT_MANIFEST, 1, 0x1030, manifest.as_bytes());
    }
    entry(&mut res, RT_VERSION, 1, 0x0030, &version_info(version)?);
    Ok(res)
}

/// Stops a release build whose C runtime would come from VCRUNTIME140.dll,
/// which a clean Windows lacks. .cargo/config.toml asks for
/// `+crt-static`, but a RUSTFLAGS variable replaces that setting. Debug
/// builds and clippy may go without. Call from a Windows MSVC build only.
pub fn require_static_crt() {
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    if release && !features.split(',').any(|f| f == "crt-static") {
        panic!("a release build needs `-C target-feature=+crt-static` (see .cargo/config.toml): add it to RUSTFLAGS");
    }
}

/// The "Copyright (c) ..." line of a LICENSE file.
pub fn copyright_line(license: &str) -> Option<&str> {
    license.lines().map(str::trim).find(|l| l.starts_with("Copyright"))
}

/// "1.2.3" or "1.2.3-beta.1" → (1 << 16 | 2, 3 << 16): the two DWORDs of a
/// VS_FIXEDFILEINFO version.
fn version_numbers(version: &str) -> Result<(u32, u32), String> {
    let core = version.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<u32> = core
        .split('.')
        .map(|p| p.parse::<u16>().map(u32::from))
        .collect::<Result<_, _>>()
        .map_err(|_| format!("version {version:?}: not numbers"))?;
    let [major, minor, patch] = parts[..] else {
        return Err(format!("version {version:?}: not major.minor.patch"));
    };
    Ok((major << 16 | minor, patch << 16))
}

/// A VS_VERSIONINFO tree: one VS_FIXEDFILEINFO, the en-US/Unicode string
/// table, and the translation that points at it.
fn version_info(v: &Version) -> Result<Vec<u8>, String> {
    let (ms, ls) = version_numbers(v.version)?;
    let mut fixed = Vec::new();
    for dword in [
        0xFEEF_04BD, // signature
        0x0001_0000, // structure version
        ms,
        ls, // file version
        ms,
        ls,          // product version
        0x3F,        // flags mask
        0,           // flags
        0x0004_0004, // VOS_NT_WINDOWS32
        1,           // VFT_APP
        0,           // subtype
        0,
        0, // date
    ] {
        fixed.extend_from_slice(&u32::to_le_bytes(dword));
    }
    let strings: Vec<Vec<u8>> = [
        ("CompanyName", "Taser"),
        ("FileDescription", v.description),
        ("FileVersion", v.version),
        ("InternalName", v.file_name),
        ("LegalCopyright", v.copyright),
        ("OriginalFilename", v.file_name),
        ("ProductName", "Taser"),
        ("ProductVersion", v.version),
    ]
    .iter()
    .map(|(key, value)| {
        let text = utf16z(value);
        let chars = (text.len() / 2) as u16;
        block(key, chars, 1, &text, &[])
    })
    .collect();
    let table = block("040904B0", 0, 1, &[], &strings);
    let string_info = block("StringFileInfo", 0, 1, &[], &[table]);
    let translation = [LANG_EN_US.to_le_bytes(), 1200u16.to_le_bytes()].concat();
    let var = block("Translation", 4, 0, &translation, &[]);
    let var_info = block("VarFileInfo", 0, 1, &[], &[var]);
    Ok(block("VS_VERSION_INFO", fixed.len() as u16, 0, &fixed, &[string_info, var_info]))
}

/// One version-resource block: wLength, wValueLength, wType, the key, the
/// value and the children, each starting on a DWORD boundary.
fn block(key: &str, value_length: u16, kind: u16, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0, 0];
    b.extend_from_slice(&value_length.to_le_bytes());
    b.extend_from_slice(&kind.to_le_bytes());
    b.extend_from_slice(&utf16z(key));
    pad4(&mut b);
    b.extend_from_slice(value);
    for child in children {
        pad4(&mut b);
        b.extend_from_slice(child);
    }
    let length = b.len() as u16;
    b[..2].copy_from_slice(&length.to_le_bytes());
    b
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn pad4(b: &mut Vec<u8>) {
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
}

/// One RESOURCEHEADER (numeric type and name) plus its data, DWORD-aligned.
fn entry(res: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    let ord = |v: u16| [0xFF, 0xFF, v as u8, (v >> 8) as u8];
    res.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    res.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    res.extend_from_slice(&ord(kind));
    res.extend_from_slice(&ord(name));
    res.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    res.extend_from_slice(&flags.to_le_bytes()); // MemoryFlags
    let lang = if kind == 0 { 0 } else { LANG_EN_US };
    res.extend_from_slice(&lang.to_le_bytes());
    res.extend_from_slice(&0u32.to_le_bytes()); // Version
    res.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    res.extend_from_slice(data);
    while !res.len().is_multiple_of(4) {
        res.push(0);
    }
}

// Run by Setup's unit tests (installer/src/main.rs includes this file).
#[cfg(test)]
mod tests {
    use super::*;

    fn word(b: &[u8], at: usize) -> usize {
        usize::from(u16_at(b, at).unwrap())
    }

    /// Walks a version block: its length fits the data, its key reads back
    /// and every child starts on a DWORD boundary and ends inside it.
    fn walk(b: &[u8], keys: &mut Vec<String>) {
        let length = word(b, 0);
        assert!(length <= b.len(), "block of {length} in {} bytes", b.len());
        let value_length = word(b, 2);
        let text = word(b, 4) == 1;
        let units: Vec<u16> = b[6..length].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let key_len = units.iter().position(|&u| u == 0).unwrap();
        keys.push(String::from_utf16(&units[..key_len]).unwrap());
        let mut at = (6 + 2 * (key_len + 1)).next_multiple_of(4);
        at += if text { 2 * value_length } else { value_length };
        while at.next_multiple_of(4) < length {
            at = at.next_multiple_of(4);
            let child = &b[at..length];
            walk(child, keys);
            at += word(child, 0);
        }
        assert!(at <= length);
    }

    #[test]
    fn version_resource_reads_back() {
        let v = Version {
            description: "Taser",
            file_name: "taser.exe",
            version: "0.3.0-beta.1",
            copyright: "Copyright (c) 2026 Ç",
        };
        let info = version_info(&v).unwrap();
        let mut keys = Vec::new();
        walk(&info, &mut keys);
        assert_eq!(word(&info, 0), info.len());
        assert_eq!(keys[..4], ["VS_VERSION_INFO", "StringFileInfo", "040904B0", "CompanyName"]);
        assert!(
            keys.contains(&"ProductVersion".to_owned())
                && keys.ends_with(&["VarFileInfo".to_owned(), "Translation".to_owned()])
        );
        let fixed = 6 + 2 * "VS_VERSION_INFO\0".len() + 2; // header, key, pad to 40
        assert_eq!(u32_at(&info, fixed), Some(0xFEEF_04BD));
        assert_eq!(u32_at(&info, fixed + 8), Some(3)); // 0.3
        assert_eq!(u32_at(&info, fixed + 12), Some(0)); // .0.0
        assert_eq!(version_numbers("1.2.3"), Ok((1 << 16 | 2, 3 << 16)));
        assert!(version_numbers("1.2").is_err() && version_numbers("x.y.z").is_err());
        assert_eq!(copyright_line("MIT License\n\nCopyright (c) 2026 A\n"), Some("Copyright (c) 2026 A"));
    }
}
