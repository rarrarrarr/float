//! Gives float.exe its icon and version details, which Explorer and Task Manager show.
//! They go in a resource file, which the linker accepts as it is. Windows' own tool for
//! making one comes with its SDK and is hard to find, and this file is simple enough.
//! See https://learn.microsoft.com/windows/win32/menurc/resource-file-formats

use std::{env, error::Error, fs, path::Path};

#[allow(dead_code)] // Only one of the looks is used here.
#[path = "src/icon.rs"]
mod icon;

const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
const US_ENGLISH: u16 = 0x409;
const UTF_16: u16 = 1200;

// Windows' numbers for the types of resources.
const ICON: u16 = 3;
const ICON_GROUP: u16 = 14;
const VERSION: u16 = 16;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");

    let mut file = Vec::new();
    add(&mut file, 0, 0, &[]); // Marks the file as this kind.
    let mut group = Vec::new();
    push(&mut group, &[0, 1, SIZES.len() as u16]);
    for (id, size) in (1..).zip(SIZES) {
        let image = image(size);
        group.extend([size as u8, size as u8, 0, 0]); // 256 is written as 0.
        push(&mut group, &[1, 32]); // planes, and bits for each pixel
        group.extend((image.len() as u32).to_le_bytes());
        push(&mut group, &[id]);
        add(&mut file, ICON, id, &image);
    }
    add(&mut file, ICON_GROUP, 1, &group);
    add(&mut file, VERSION, 1, &version()?);

    let path = Path::new(&env::var("OUT_DIR")?).join("float.res");
    fs::write(&path, file)?;
    println!("cargo:rustc-link-arg-bins={}", path.display());
    Ok(())
}

fn push(bytes: &mut Vec<u8>, numbers: &[u16]) {
    bytes.extend(numbers.iter().flat_map(|number| number.to_le_bytes()));
}

/// Most things in these files start at a multiple of 4 bytes.
fn pad(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}

fn add(file: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    const HEADER_SIZE: u32 = 32;
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(HEADER_SIZE.to_le_bytes());
    push(file, &[0xffff, kind, 0xffff, id]); // 0xffff means a number follows, not a name.
    push(file, &[0, 0, 0, US_ENGLISH, 0, 0, 0, 0]);
    file.extend(data);
    pad(file);
}

/// One size of the icon: a bitmap from the bottom row up, with no file header.
fn image(size: u32) -> Vec<u8> {
    let pixels = icon::pixels(icon::Look::Casting, size);
    let mut image = Vec::new();
    // Twice the height, because of the mask at the end.
    for number in [40, size, size * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        image.extend(number.to_le_bytes());
    }
    for row in pixels.chunks((size * 4) as usize).rev() {
        for pixel in row.chunks(4) {
            image.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    // The mask is only for screens that can't show see-through pixels, but has to be there.
    let mask = size.next_multiple_of(32) / 8 * size;
    image.resize(image.len() + mask as usize, 0);
    image
}

fn version() -> Result<Vec<u8>, Box<dyn Error>> {
    let text = env::var("CARGO_PKG_VERSION")?;
    let part = |name| Ok::<u32, Box<dyn Error>>(env::var(name)?.parse()?);
    let high = part("CARGO_PKG_VERSION_MAJOR")? << 16 | part("CARGO_PKG_VERSION_MINOR")?;
    let low = part("CARGO_PKG_VERSION_PATCH")? << 16;

    // The version twice, for the file and the product. 0x40004 is Windows, and 1 a program.
    let fixed = [
        0xfeef04bd, 0x10000, high, low, high, low, 0x3f, 0, 0x40004, 1, 0, 0, 0,
    ];
    let fixed: Vec<u8> = fixed.into_iter().flat_map(u32::to_le_bytes).collect();
    let details = [
        ("FileDescription", "float"), // Task Manager and Startup apps show this as the name.
        ("FileVersion", &text),
        ("InternalName", "float"),
        ("OriginalFilename", "float.exe"),
        ("ProductName", "float"),
        ("ProductVersion", &text),
    ]
    .map(|(name, text)| {
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let mut value = Vec::new();
        push(&mut value, &text);
        block(name, text.len(), true, &value, &[])
    });
    let mut language = Vec::new();
    push(&mut language, &[US_ENGLISH, UTF_16]);

    let table = block(
        &format!("{US_ENGLISH:04x}{UTF_16:04x}"),
        0,
        true,
        &[],
        &details,
    );
    let translation = block("Translation", language.len(), false, &language, &[]);
    let children = [
        block("StringFileInfo", 0, true, &[], &[table]),
        block("VarFileInfo", 0, true, &[], &[translation]),
    ];
    Ok(block(
        "VS_VERSION_INFO",
        fixed.len(),
        false,
        &fixed,
        &children,
    ))
}

/// Version details are blocks inside blocks. `length` is in characters for text.
fn block(name: &str, length: usize, is_text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut block = Vec::new();
    push(&mut block, &[0, length as u16, is_text.into()]);
    push(
        &mut block,
        &name.encode_utf16().chain([0]).collect::<Vec<_>>(),
    );
    pad(&mut block);
    block.extend(value);
    for child in children {
        pad(&mut block);
        block.extend(child);
    }
    let size = block.len() as u16;
    block[..2].copy_from_slice(&size.to_le_bytes());
    block
}
