//! Menanam `assets/icon.ico` ke dalam exe. Toolchain GNU bawaan rustup tidak
//! menyertakan `windres`, jadi object COFF berisi section `.rsrc` ditulis langsung.

use std::path::Path;

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const LANG_NEUTRAL: u32 = 0;
const SUBDIRECTORY: u32 = 0x8000_0000;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let ico = std::fs::read("assets/icon.ico").expect("assets/icon.ico tidak ada");
    let obj = Path::new(&std::env::var("OUT_DIR").unwrap()).join("icon.o");
    std::fs::write(&obj, coff(&ico)).unwrap();
    println!("cargo:rustc-link-arg-bins={}", obj.display());
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}

fn u32_at(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize
}

/// Direktori resource dengan entri bernomor `(id, offset)`.
fn directory(out: &mut Vec<u8>, entries: &[(u32, u32)]) {
    out.extend([0; 14]);
    out.extend((entries.len() as u16).to_le_bytes());
    for (id, offset) in entries {
        out.extend(id.to_le_bytes());
        out.extend(offset.to_le_bytes());
    }
}

fn dir_size(entries: usize) -> u32 {
    16 + 8 * entries as u32
}

fn coff(ico: &[u8]) -> Vec<u8> {
    let count = u16_at(ico, 4) as usize;
    // Grup ikon memakai header ICO yang sama, tetapi offset diganti nomor resource.
    let mut group = ico[..6].to_vec();
    let mut blobs: Vec<Vec<u8>> = Vec::new();
    for i in 0..count {
        let entry = &ico[6 + 16 * i..22 + 16 * i];
        let (size, offset) = (u32_at(entry, 8), u32_at(entry, 12));
        group.extend(&entry[..12]);
        group.extend((i as u16 + 1).to_le_bytes());
        blobs.push(ico[offset..offset + size].to_vec());
    }
    blobs.push(group);

    // Urutan: akar, dua direktori jenis, satu direktori bahasa per resource,
    // entri data, lalu isinya.
    let icons_dir = dir_size(2);
    let group_dir = icons_dir + dir_size(count);
    let langs = group_dir + dir_size(1);
    let entries = langs + dir_size(1) * blobs.len() as u32;
    let lang = |i: usize| (langs + dir_size(1) * i as u32) | SUBDIRECTORY;

    let mut rsrc = Vec::new();
    directory(
        &mut rsrc,
        &[
            (RT_ICON, icons_dir | SUBDIRECTORY),
            (RT_GROUP_ICON, group_dir | SUBDIRECTORY),
        ],
    );
    let icons: Vec<_> = (0..count).map(|i| (i as u32 + 1, lang(i))).collect();
    directory(&mut rsrc, &icons);
    directory(&mut rsrc, &[(1, lang(count))]);
    for i in 0..blobs.len() as u32 {
        directory(&mut rsrc, &[(LANG_NEUTRAL, entries + 16 * i)]);
    }
    let mut relocations = Vec::new();
    let mut data = entries + 16 * blobs.len() as u32;
    for blob in &blobs {
        // Alamat final diisi linker: IMAGE_REL_AMD64_ADDR32NB terhadap simbol 0.
        relocations.extend((rsrc.len() as u32).to_le_bytes());
        relocations.extend(0u32.to_le_bytes());
        relocations.extend(3u16.to_le_bytes());
        for v in [data, blob.len() as u32, 0, 0] {
            rsrc.extend(v.to_le_bytes());
        }
        data += (blob.len() as u32).next_multiple_of(8);
    }
    for blob in &blobs {
        rsrc.extend(blob);
        rsrc.resize(rsrc.len().next_multiple_of(8), 0);
    }

    let raw = 20 + 40;
    let reloc_at = raw + rsrc.len() as u32;
    let symbols_at = reloc_at + relocations.len() as u32;
    let mut out = Vec::new();
    // Header COFF: AMD64, satu section, satu simbol.
    out.extend(0x8664u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    for v in [0, symbols_at, 1, 0] {
        out.extend(v.to_le_bytes());
    }
    // Header section: data terinisialisasi, bisa dibaca.
    out.extend(b".rsrc\0\0\0");
    for v in [0, 0, rsrc.len() as u32, raw, reloc_at, 0] {
        out.extend(v.to_le_bytes());
    }
    out.extend((blobs.len() as u16).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(0x4000_0040u32.to_le_bytes());
    out.extend(rsrc);
    out.extend(relocations);
    // Simbol section (static), lalu tabel string kosong.
    out.extend(b".rsrc\0\0\0");
    out.extend(0u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend([3, 0]);
    out.extend(4u32.to_le_bytes());
    out
}
