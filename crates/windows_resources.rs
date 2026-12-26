//! Shared build script support. Only the selected binary links its .res file.
use std::{env, fs, path::PathBuf};

const EN_US: u16 = 0x0409;
const UNICODE: u16 = 1200;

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
        if kind == 0 { 0 } else { EN_US },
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

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

// VS_VERSIONINFO and its children share a header. Text lengths count UTF-16
// units, binary lengths count bytes. Only the start of each child is padded.
fn block(
    key: &str,
    text: bool,
    value: &[u8],
    children: impl IntoIterator<Item = Vec<u8>>,
) -> Vec<u8> {
    let mut out = vec![0, 0];
    let len = if text { value.len() / 2 } else { value.len() };
    out.extend(u16::try_from(len).unwrap().to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(wide(key));
    out.resize(out.len().next_multiple_of(4), 0);
    out.extend(value);
    for child in children {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(child);
    }
    let size = u16::try_from(out.len()).unwrap();
    out[..2].copy_from_slice(&size.to_le_bytes());
    out
}

fn version_info(name: &str, description: &str) -> Vec<u8> {
    let version = env!("CARGO_PKG_VERSION");
    let component = |n: &str| {
        u32::from(
            n.parse::<u16>()
                .expect("Windows version component exceeds 65535"),
        )
    };
    let high = component(env!("CARGO_PKG_VERSION_MAJOR")) << 16
        | component(env!("CARGO_PKG_VERSION_MINOR"));
    let low = component(env!("CARGO_PKG_VERSION_PATCH")) << 16;
    // VS_FIXEDFILEINFO: file and product versions both use major.minor.patch.0.
    let fixed: Vec<u8> = [
        0xfeef04bd, 0x00010000, high, low, high, low, 0x3f, 0, 0x00040004,
        1, // flags mask, flags, VOS_NT_WINDOWS32, VFT_APP
        0, 0, 0, // subtype and date
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let filename = format!("{name}.exe");
    let strings = [
        ("CompanyName", "BitNet contributors"),
        ("FileDescription", description),
        ("FileVersion", version),
        ("InternalName", name),
        ("OriginalFilename", &filename),
        ("ProductName", "BitNet"),
        ("ProductVersion", version),
    ]
    .into_iter()
    .map(|(key, value)| block(key, true, &wide(value), []));
    let table = block(&format!("{EN_US:04X}{UNICODE:04X}"), true, &[], strings);
    let translation = [EN_US, UNICODE].map(u16::to_le_bytes).concat();
    let var = block("Translation", false, &translation, []);
    block(
        "VS_VERSION_INFO",
        false,
        &fixed,
        [
            block("StringFileInfo", true, &[], [table]),
            block("VarFileInfo", true, &[], [var]),
        ],
    )
}

pub fn embed(programs: &[(&str, &str)]) {
    if !env::var("TARGET").unwrap().ends_with("windows-msvc") {
        return;
    }
    let icon = include_bytes!("bitnet-desktop/icons/bitnet.ico");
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
    resource(&mut out, 14, 101, &group);

    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let icons_len = out.len();
    for &(name, description) in programs {
        out.truncate(icons_len);
        resource(&mut out, 16, 1, &version_info(name, description));
        let path = dir.join(format!("{name}.res"));
        fs::write(&path, &out).unwrap();
        println!("cargo:rustc-link-arg-bin={name}={}", path.display());
    }
}
