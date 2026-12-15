use std::{env, fs, path::PathBuf};

// MSVC link.exe accepts .res directly. Each ICO entry becomes an RT_ICON
// and its directory offset is replaced by the resource ID in RT_GROUP_ICON.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, bytes: &[u8]) {
    out.extend((bytes.len() as u32).to_le_bytes());
    for word in [
        32,
        0,
        0xffff,
        kind,
        0xffff,
        id,
        0,
        0,
        if kind == 0 { 0 } else { 0x1030 },
        0,
        0,
        0,
        0,
        0,
    ] {
        out.extend(word.to_le_bytes());
    }
    out.extend(bytes);
    out.resize(out.len().next_multiple_of(4), 0);
}
fn main() {
    if env::var("TARGET").unwrap().ends_with("windows-msvc") {
        let icon = include_bytes!("icons/bitnet.ico");
        let count = u16::from_le_bytes([icon[4], icon[5]]);
        let mut group = icon[..6].to_vec();
        let mut out = vec![];
        resource(&mut out, 0, 0, &[]);
        for i in 0..count {
            let entry = &icon[6 + 16 * usize::from(i)..];
            let size = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let start = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            resource(&mut out, 3, i + 1, &icon[start..start + size]);
            group.extend(&entry[..12]);
            group.extend((i + 1).to_le_bytes());
        }
        resource(&mut out, 14, 1, &group);
        let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("bitnet.res");
        fs::write(&path, out).unwrap();
        println!("cargo:rustc-link-arg-bins={}", path.display());
    }
}
