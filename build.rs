//! Puts `assets/icon.ico` into the exe, so Explorer, the taskbar and the sign-in window show it.
//!
//! The linker takes a compiled resource file (`.res`), a simple enough format to write here
//! instead of adding a dependency or needing the Windows SDK's `rc.exe`.

use std::path::Path;
use std::{env, fs};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
/// Explorer shows the icon group with the lowest ID. `login_window.rs` loads it by this ID too.
const APP_ICON: u16 = 1;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=assets/icon.ico");
    // Only the MSVC linker takes `.res` files.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let ico = fs::read("assets/icon.ico").expect("reading assets/icon.ico");
    let res = Path::new(&env::var_os("OUT_DIR").expect("set by cargo")).join("icon.res");
    fs::write(&res, resources(&ico)).expect("writing icon.res");
    println!("cargo::rustc-link-arg-bins={}", res.display());
}

/// An `.ico` file as `.res` bytes: one resource per picture, then the group that lists them.
fn resources(ico: &[u8]) -> Vec<u8> {
    let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]) as usize;
    assert_eq!((u16_at(0), u16_at(2)), (0, 1), "assets/icon.ico is not an icon");

    let mut res = Vec::new();
    push(&mut res, 0, 0, &[]); // Every .res file starts with an empty entry.
    let mut group = ico[..6].to_vec();
    for id in 1..=u16_at(4) {
        // 16 bytes per picture: 8 of size and color info, then the data's length and offset.
        let entry = 6 + 16 * (id as usize - 1);
        let (len, offset) = (u32_at(entry + 8), u32_at(entry + 12));
        push(&mut res, RT_ICON, id, &ico[offset..offset + len]);
        // The group's entries are the same, except that the offset becomes the picture's ID.
        group.extend(&ico[entry..entry + 12]);
        group.extend(id.to_le_bytes());
    }
    push(&mut res, RT_GROUP_ICON, APP_ICON, &group);
    res
}

/// Append one resource: a 32-byte header, then the data padded to 4 bytes.
fn push(res: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(32u32.to_le_bytes());
    for ordinal in [kind, id] {
        res.extend(0xffffu16.to_le_bytes()); // "a number follows, not a name"
        res.extend(ordinal.to_le_bytes());
    }
    res.extend([0; 16]); // Data version, memory flags, language, version, characteristics.
    res.extend(data);
    res.resize(res.len().next_multiple_of(4), 0);
}
