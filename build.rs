//! Embeds the Windows application manifest and icon.
//!
//! The resources are written straight into a `.res` file, which both
//! Microsoft's linker and LLD accept as an input. That keeps cross-builds
//! from Linux working: no `rc.exe` or `mt.exe` is needed.

use embed_manifest::manifest::ExecutionLevel;
use embed_manifest::new_manifest;
use std::path::PathBuf;

#[path = "src/icon.rs"]
mod icon;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;
const ICON_SIZES: [usize; 7] = [16, 24, 32, 48, 64, 128, 256];

/// Appends one resource (numeric type and name) in `.res` format.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes()); // header size
    out.extend_from_slice(&[0xff, 0xff]);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&[0xff, 0xff]);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // data version
    out.extend_from_slice(&0x1030u16.to_le_bytes()); // moveable, pure, discardable
    out.extend_from_slice(&0x0409u16.to_le_bytes()); // language: en-US
    out.extend_from_slice(&0u32.to_le_bytes()); // version
    out.extend_from_slice(&0u32.to_le_bytes()); // characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

/// One icon image as a 32-bit device-independent bitmap with an (empty)
/// transparency mask, which is how icons are stored in resources.
fn icon_image(size: usize) -> Vec<u8> {
    let rgba = icon::icon_rgba(size);
    let mask_row = size.div_ceil(32) * 4;
    let mut out = Vec::with_capacity(40 + size * size * 4 + mask_row * size);
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // image + mask
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    out.extend_from_slice(&0u32.to_le_bytes()); // uncompressed
    out.extend_from_slice(&((size * size * 4 + mask_row * size) as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for y in (0..size).rev() {
        for x in 0..size {
            let i = (y * size + x) * 4;
            out.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    out.resize(out.len() + mask_row * size, 0);
    out
}

fn resources(manifest: &str) -> Vec<u8> {
    let mut out = Vec::new();
    // Every .res file starts with an empty resource entry.
    out.extend_from_slice(&[
        0, 0, 0, 0, 0x20, 0, 0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    group.extend_from_slice(&(ICON_SIZES.len() as u16).to_le_bytes());
    for (index, size) in ICON_SIZES.into_iter().enumerate() {
        let id = index as u16 + 1;
        let image = icon_image(size);
        resource(&mut out, RT_ICON, id, &image);
        let dimension = if size >= 256 { 0 } else { size as u8 };
        group.extend_from_slice(&[dimension, dimension, 0, 0]);
        group.extend_from_slice(&1u16.to_le_bytes()); // planes
        group.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        group.extend_from_slice(&(image.len() as u32).to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
    }
    resource(&mut out, RT_GROUP_ICON, 1, &group);
    resource(&mut out, RT_MANIFEST, 1, manifest.as_bytes());
    out
}

/// The text of a string literal starting at `source[0]`, which is either
/// `"` or the `r` of a raw string. `None` if there is no literal there.
fn string_literal(source: &str) -> Option<String> {
    let bytes = source.as_bytes();
    if bytes.first() == Some(&b'r') {
        let hashes = bytes[1..].iter().take_while(|b| **b == b'#').count();
        if bytes.get(1 + hashes) != Some(&b'"') {
            return None;
        }
        let body = &source[2 + hashes..];
        let end = body.find(&format!("\"{}", "#".repeat(hashes)))?;
        return Some(body[..end].to_owned());
    }
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = source[1..].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '0' => out.push('\0'),
                '\n' => {
                    // A line continuation swallows the indentation that follows.
                    while chars.peek().is_some_and(|c| c.is_whitespace()) {
                        chars.next();
                    }
                }
                'u' => {
                    let mut digits = String::new();
                    chars.next(); // {
                    for d in chars.by_ref() {
                        if d == '}' {
                            break;
                        }
                        digits.push(d);
                    }
                    out.push(char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?);
                }
                'x' => {
                    let digits: String = chars.by_ref().take(2).collect();
                    out.push(char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?);
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

/// Collects the text of every `t!("…")` in a source file.
fn translatable(source: &str, found: &mut std::collections::BTreeSet<String>) {
    let mut rest = source;
    while let Some(at) = rest.find("t!(") {
        let before = rest[..at].chars().next_back();
        let after = rest[at + 3..].trim_start();
        rest = &rest[at + 3..];
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue; // assert!(, format!(, …
        }
        if let Some(text) = string_literal(after) {
            found.insert(text);
        }
    }
}

fn scan(dir: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            scan(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") && !path.ends_with("i18n.rs") {
            translatable(&std::fs::read_to_string(&path).unwrap_or_default(), found);
        }
    }
}

/// Writes the list of every translatable text, for `src/i18n.rs`.
fn collect_strings() {
    println!("cargo:rerun-if-changed=src");
    let mut found = std::collections::BTreeSet::new();
    scan(std::path::Path::new("src"), &mut found);
    let mut out = String::from("pub static STRINGS: &[&str] = &[\n");
    for text in &found {
        out.push_str(&format!("    {text:?},\n"));
    }
    out.push_str("];\n");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by cargo"));
    std::fs::write(out_dir.join("strings.rs"), out).expect("unable to write the list of texts");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    collect_strings();
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    // Managing Hyper-V needs elevation for administrators; members of the
    // "Hyper-V Administrators" group run without a prompt. Set
    // SUPERV_EXECUTION_LEVEL=asInvoker to build a variant that never asks
    // for elevation at startup (it offers "Restart as administrator" instead).
    println!("cargo:rerun-if-env-changed=SUPERV_EXECUTION_LEVEL");
    let level = match std::env::var("SUPERV_EXECUTION_LEVEL").as_deref() {
        Ok("asInvoker") => ExecutionLevel::AsInvoker,
        Ok("requireAdministrator") => ExecutionLevel::RequireAdministrator,
        Ok("highestAvailable") | Err(_) => ExecutionLevel::HighestAvailable,
        Ok(other) => panic!("SUPERV_EXECUTION_LEVEL: unknown level {other:?}"),
    };
    let manifest = new_manifest("SuperV.Manager").requested_execution_level(level);

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by cargo"));
        let path = out_dir.join("super-v-manager.res");
        std::fs::write(&path, resources(&manifest.to_string())).expect("unable to write the resource file");
        println!("cargo:rustc-link-arg-bins={}", path.display());
        println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
    } else {
        // GNU toolchains cannot link .res files; the manifest alone is
        // embedded there (the window still gets its icon at run time).
        embed_manifest::embed_manifest(manifest).expect("unable to embed the manifest");
    }
}
