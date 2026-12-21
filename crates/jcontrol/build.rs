//! Gives jcontrol.exe its icon: Explorer, the Start menu, the taskbar and Settings > Apps take
//! a program's icon from its first icon group resource, and the installer's shortcut and Apps
//! entry point at the exe for theirs.
//!
//! For a Windows MSVC target this turns `packaging/windows/jcontrol.ico` into a compiled
//! resource (`.res`) file in `OUT_DIR` and hands it to the linker, which takes `.res` files
//! as input. The file is written here, byte by byte, so the build needs no resource compiler
//! and no build dependency. Other targets build nothing.
//!
//! The `.ico` is drawn by `src/tray/icon.rs`, whose test checks it is the app icon.

use std::path::{Path, PathBuf};

/// `RT_ICON`: one image of an icon.
const RT_ICON: u16 = 3;
/// `RT_GROUP_ICON`: the directory of an icon's images.
const RT_GROUP_ICON: u16 = 14;
/// `MOVEABLE | DISCARDABLE`, as resource compilers write for an icon's images.
const IMAGE_FLAGS: u16 = 0x1010;
/// `MOVEABLE | PURE | DISCARDABLE`, as they write for its group.
const GROUP_FLAGS: u16 = 0x1030;
/// The group's resource ID: the only group, so the one Windows shows.
const GROUP_ID: u16 = 1;

fn main() -> Result<(), String> {
    let ico = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/jcontrol.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    println!("cargo:rerun-if-changed=build.rs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || env != "msvc" {
        return Ok(());
    }
    let bytes = std::fs::read(&ico).map_err(|e| format!("reading {}: {e}", ico.display()))?;
    let res = res_from_ico(&bytes).map_err(|e| format!("{}: {e}", ico.display()))?;
    let out = PathBuf::from(std::env::var("OUT_DIR").map_err(|e| format!("OUT_DIR: {e}"))?)
        .join("jcontrol.res");
    std::fs::write(&out, res).map_err(|e| format!("writing {}: {e}", out.display()))?;
    println!("cargo:rustc-link-arg-bin=jcontrol={}", out.display());
    Ok(())
}

/// A `.res` file holding each image of `ico` as an `RT_ICON` resource, IDs from 1, and an
/// `RT_GROUP_ICON` resource listing them.
fn res_from_ico(ico: &[u8]) -> Result<Vec<u8>, String> {
    let u16_at = |at: usize| -> Result<u16, String> {
        ico.get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .ok_or_else(|| "truncated icon directory".to_owned())
    };
    let u32_at = |at: usize| -> Result<u32, String> {
        ico.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "truncated icon directory".to_owned())
    };
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return Err("not an .ico file".to_owned());
    }
    let count = u16_at(4)?;
    if count == 0 {
        return Err("no images".to_owned());
    }

    // A .res file opens with an empty entry, which marks it as 32-bit.
    let mut res = Vec::new();
    entry(&mut res, 0, 0, 0, &[]);
    // GRPICONDIR: reserved, type 1 (icon), the image count, then one 14-byte entry per image.
    let mut group = Vec::new();
    group.extend_from_slice(&[0, 0, 1, 0]);
    group.extend_from_slice(&count.to_le_bytes());
    for i in 0..count {
        let dir = 6 + 16 * usize::from(i);
        let len = u32_at(dir + 8)? as usize;
        let offset = u32_at(dir + 12)? as usize;
        let image = ico
            .get(offset..offset + len)
            .ok_or_else(|| format!("image {i} lies outside the file"))?;
        let id = i + 1;
        entry(&mut res, RT_ICON, id, IMAGE_FLAGS, image);
        // Width, height, colour count, reserved, planes and bit count are the ICONDIRENTRY's
        // first 12 bytes; the image's resource ID takes the place of its file offset.
        group.extend_from_slice(&ico[dir..dir + 12]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    entry(&mut res, RT_GROUP_ICON, GROUP_ID, GROUP_FLAGS, &group);
    Ok(res)
}

/// Appends one resource: its 32-byte header (numeric type and name, language neutral), then
/// `data`, padded to four bytes.
fn entry(res: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    res.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    res.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    res.extend_from_slice(&[0xff, 0xff]);
    res.extend_from_slice(&kind.to_le_bytes()); // TYPE, an ordinal
    res.extend_from_slice(&[0xff, 0xff]);
    res.extend_from_slice(&name.to_le_bytes()); // NAME, an ordinal
    res.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    res.extend_from_slice(&flags.to_le_bytes()); // MemoryFlags
    res.extend_from_slice(&0u16.to_le_bytes()); // LanguageId: neutral
    res.extend_from_slice(&0u32.to_le_bytes()); // Version
    res.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    res.extend_from_slice(data);
    res.resize(res.len().next_multiple_of(4), 0);
}
