//! Gives `isle-app.exe` and `isle.exe` their icon and the details Explorer and Task Manager
//! show: a name and the version.
//!
//! The toolchain has no resource compiler, so this writes the compiled form (a `.res` file)
//! itself and hands it to the linker: lld takes `.res` files as they are. The icon is the
//! tray icon's drawing, so the programs still ship no icon file.

#[path = "src/host/icon.rs"]
mod icon;

use std::path::Path;

/// The kinds of resource, as Windows numbers them.
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
/// The sizes Windows asks for, from the title bar's to Explorer's largest.
// shortcut: the largest is stored as a plain bitmap, a quarter of a megabyte in each program;
// as a PNG it would be a few kilobytes, once there is a reason to compress in a build script.
const SIZES: [usize; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/host/icon.rs");
    // (on other systems this crate is empty, and their linkers know no .res)
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let out = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let version = std::env::var("CARGO_PKG_VERSION").expect("cargo sets the version");
    for (bin, description) in [("isle-app", "Isle"), ("isle", "Isle command line")] {
        let path = Path::new(&out).join(format!("{bin}.res"));
        std::fs::write(&path, resources(description, &format!("{bin}.exe"), &version)).expect("write the .res file");
        println!("cargo:rustc-link-arg-bin={bin}={}", path.display());
    }
}

/// A whole `.res` file: the icon in every size, the group that lists them, and the version.
fn resources(description: &str, file: &str, version: &str) -> Vec<u8> {
    // Every .res file begins with this empty entry.
    let mut res = vec![0, 0, 0, 0, 32, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0];
    res.resize(32, 0);
    // The group is a .ico file's directory, with the id of each picture where the file has its place.
    let mut group = vec![0, 0, 1, 0];
    group.extend((SIZES.len() as u16).to_le_bytes());
    for (id, size) in (1u16..).zip(SIZES) {
        let image = icon_image(size);
        group.extend([size as u8, size as u8, 0, 0]); // (256 is written as 0)
        group.extend(1u16.to_le_bytes()); // planes
        group.extend(32u16.to_le_bytes()); // bits per pixel
        group.extend((image.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
        entry(&mut res, RT_ICON, id, &image);
    }
    entry(&mut res, RT_GROUP_ICON, 1, &group);
    entry(&mut res, RT_VERSION, 1, &version_info(description, file, version));
    res
}

/// One entry of a `.res` file: its header, then the data, padded to four bytes.
fn entry(res: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(32u32.to_le_bytes()); // the header's length: kind and id are numbers, so it never differs
    for number in [kind, id] {
        res.extend([0xFF, 0xFF]);
        res.extend(number.to_le_bytes());
    }
    res.extend([0; 4]); // data version
    res.extend(0x0030u16.to_le_bytes()); // memory flags, as every resource compiler writes them
    res.extend(0x0409u16.to_le_bytes()); // language: US English
    res.extend([0; 8]); // version and characteristics
    res.extend(data);
    res.resize(res.len().next_multiple_of(4), 0);
}

/// One picture of the icon as a `.ico` holds it: a bitmap header, the rows from the bottom
/// up, and a 1-bit mask that is required and unused (the alpha channel decides).
fn icon_image(size: usize) -> Vec<u8> {
    let mut image = Vec::new();
    image.extend(40u32.to_le_bytes()); // the header's length
    image.extend((size as u32).to_le_bytes());
    image.extend((2 * size as u32).to_le_bytes()); // the height counts the mask too
    image.extend(1u16.to_le_bytes()); // planes
    image.extend(32u16.to_le_bytes()); // bits per pixel
    image.extend([0; 24]); // not compressed; the remaining fields may be 0
    for row in icon::pill_bgra(size).chunks_exact(size * 4).rev() {
        image.extend(row);
    }
    image.resize(image.len() + size.div_ceil(32) * 4 * size, 0); // a row of the mask is padded to 32 bits
    image
}

/// The version resource: the numbers in binary, and the texts for the language US English.
fn version_info(description: &str, file: &str, version: &str) -> Vec<u8> {
    let mut parts = version.split(['.', '-', '+']).map(|part| part.parse::<u32>().unwrap_or(0));
    let mut part = || parts.next().unwrap_or(0);
    let (most, least) = (part() << 16 | part(), part() << 16);
    // VS_FIXEDFILEINFO: signature, its own version, file version, product version, flags
    // (mask and value), system (32-bit Windows NT), type (application), subtype, date.
    let fixed = [0xFEEF_04BD, 0x0001_0000, most, least, most, least, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0];
    let fixed: Vec<u8> = fixed.into_iter().flat_map(u32::to_le_bytes).collect();
    let texts = [
        ("FileDescription", description),
        ("FileVersion", version),
        ("LegalCopyright", "Copyright (c) 2026 Isle contributors"),
        ("OriginalFilename", file),
        ("ProductName", "Isle"),
        ("ProductVersion", version),
    ];
    let texts: Vec<_> = texts.iter().map(|(name, text)| node(name, &utf16(text), true, &[])).collect();
    // "040904b0": US English, Unicode. `Translation` says the same in numbers.
    let table = node("040904b0", &[], true, &texts);
    let strings = node("StringFileInfo", &[], true, &[table]);
    let translation = node("Translation", &[0x09, 0x04, 0xB0, 0x04], false, &[]);
    let var = node("VarFileInfo", &[], true, &[translation]);
    node("VS_VERSION_INFO", &fixed, false, &[strings, var])
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// One node of the version resource: its length, the length of its value (in characters for
/// text, in bytes otherwise), whether the value is text, its name, the value, and the nodes
/// inside it. Name, value and every node begin on a four-byte boundary.
fn node(name: &str, value: &[u8], text: bool, inside: &[Vec<u8>]) -> Vec<u8> {
    let mut node = vec![0, 0]; // the length: known at the end
    let value_len = if text { value.len() / 2 } else { value.len() };
    node.extend((value_len as u16).to_le_bytes());
    node.extend((text as u16).to_le_bytes());
    node.extend(utf16(name));
    for part in std::iter::once(value).chain(inside.iter().map(Vec::as_slice)) {
        node.resize(node.len().next_multiple_of(4), 0);
        node.extend(part);
    }
    let len = (node.len() as u16).to_le_bytes();
    node[..2].copy_from_slice(&len);
    node
}
