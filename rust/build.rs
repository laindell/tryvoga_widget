//! Pure-Rust, zero-dependency Windows PE resource compiler (build.rs).
//! Embeds RT_VERSION (CompanyName = "Kawoman", FileDescription = "Віджет Тривога")
//! and RT_ICON / RT_GROUP_ICON from assets/tryvoga.ico as an x86_64 COFF .rsrc object.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

const LANG_EN_US: u16 = 0x0409;
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;

fn align4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_wstr(buf: &mut Vec<u8>, s: &str) {
    for u in s.encode_utf16() {
        push_u16(buf, u);
    }
    push_u16(buf, 0);
}

fn patch_u16(buf: &mut [u8], pos: usize, v: u16) {
    let b = v.to_le_bytes();
    buf[pos] = b[0];
    buf[pos + 1] = b[1];
}

fn build_string_block(key: &str, value: &str) -> Vec<u8> {
    let mut b = Vec::new();
    push_u16(&mut b, 0); // wLength placeholder
    let val_utf16_len = value.encode_utf16().count() as u16 + 1; // in WORDs incl null
    push_u16(&mut b, val_utf16_len); // wValueLength
    push_u16(&mut b, 1); // wType = 1 (text)
    push_wstr(&mut b, key);
    align4(&mut b);
    push_wstr(&mut b, value);
    let len = b.len() as u16;
    patch_u16(&mut b, 0, len);
    b
}

fn build_string_table(lang_cp: &str, pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut b = Vec::new();
    push_u16(&mut b, 0); // wLength placeholder
    push_u16(&mut b, 0); // wValueLength = 0
    push_u16(&mut b, 1); // wType = 1 (text)
    push_wstr(&mut b, lang_cp);
    align4(&mut b);
    for &(k, v) in pairs {
        align4(&mut b);
        b.extend_from_slice(&build_string_block(k, v));
    }
    let len = b.len() as u16;
    patch_u16(&mut b, 0, len);
    b
}

fn build_string_file_info(lang_cp: &str, pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut b = Vec::new();
    push_u16(&mut b, 0);
    push_u16(&mut b, 0);
    push_u16(&mut b, 1);
    push_wstr(&mut b, "StringFileInfo");
    align4(&mut b);
    b.extend_from_slice(&build_string_table(lang_cp, pairs));
    let len = b.len() as u16;
    patch_u16(&mut b, 0, len);
    b
}

fn build_var_file_info(lang: u16, codepage: u16) -> Vec<u8> {
    let mut var = Vec::new();
    push_u16(&mut var, 0);
    push_u16(&mut var, 4); // 4 bytes: two u16 values
    push_u16(&mut var, 0); // binary
    push_wstr(&mut var, "Translation");
    align4(&mut var);
    push_u16(&mut var, lang);
    push_u16(&mut var, codepage);
    let vlen = var.len() as u16;
    patch_u16(&mut var, 0, vlen);

    let mut vfi = Vec::new();
    push_u16(&mut vfi, 0);
    push_u16(&mut vfi, 0);
    push_u16(&mut vfi, 1);
    push_wstr(&mut vfi, "VarFileInfo");
    align4(&mut vfi);
    vfi.extend_from_slice(&var);
    let len = vfi.len() as u16;
    patch_u16(&mut vfi, 0, len);
    vfi
}

fn parse_pkg_version() -> (u16, u16, u16) {
    let raw = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.4.9".to_string());
    let mut parts = raw.split('.');
    let major = parts.next().and_then(|s| s.parse::<u16>().ok()).unwrap_or(1);
    let minor = parts.next().and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    (major, minor, patch)
}

fn build_version_info() -> Vec<u8> {
    let (major, minor, patch) = parse_pkg_version();
    let ver_ms = ((major as u32) << 16) | (minor as u32);
    let ver_ls = (patch as u32) << 16;
    let ver_str = format!("{major}.{minor}.{patch}.0");

    let mut b = Vec::new();
    push_u16(&mut b, 0); // wLength placeholder
    push_u16(&mut b, 52); // sizeof(VS_FIXEDFILEINFO)
    push_u16(&mut b, 0); // wType = 0 (binary)
    push_wstr(&mut b, "VS_VERSION_INFO");
    align4(&mut b);

    // VS_FIXEDFILEINFO (52 bytes)
    push_u32(&mut b, 0xFEEF_04BD); // dwSignature
    push_u32(&mut b, 0x0001_0000); // dwStrucVersion
    push_u32(&mut b, ver_ms); // dwFileVersionMS
    push_u32(&mut b, ver_ls); // dwFileVersionLS
    push_u32(&mut b, ver_ms); // dwProductVersionMS
    push_u32(&mut b, ver_ls); // dwProductVersionLS
    push_u32(&mut b, 0x0000_003F); // dwFileFlagsMask
    push_u32(&mut b, 0x0000_0000); // dwFileFlags
    push_u32(&mut b, 0x0004_0004); // VOS_NT_WINDOWS32
    push_u32(&mut b, 0x0000_0001); // VFT_APP
    push_u32(&mut b, 0); // dwFileSubtype
    push_u32(&mut b, 0); // dwFileDateMS
    push_u32(&mut b, 0); // dwFileDateLS

    align4(&mut b);
    let pairs = [
        ("CompanyName", "Kawoman"),
        ("FileDescription", "Віджет Тривога"),
        ("FileVersion", ver_str.as_str()),
        ("InternalName", "tryvoga_widget"),
        ("LegalCopyright", "Copyright © 2026 Kawoman"),
        ("OriginalFilename", "tryvoga_widget.exe"),
        ("ProductName", "Віджет Тривога"),
        ("ProductVersion", ver_str.as_str()),
    ];
    b.extend_from_slice(&build_string_file_info("040904b0", &pairs));
    align4(&mut b);
    b.extend_from_slice(&build_var_file_info(LANG_EN_US, 0x04B0));

    let len = b.len() as u16;
    patch_u16(&mut b, 0, len);
    b
}

fn read_ico(path: &PathBuf) -> Option<(Vec<Vec<u8>>, Vec<u8>)> {
    let data = fs::read(path).ok()?;
    if data.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([data[0], data[1]]);
    let ico_type = u16::from_le_bytes([data[2], data[3]]);
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 || data.len() < 6 + count * 16 {
        return None;
    }
    let mut blobs = Vec::with_capacity(count);
    let mut grp = Vec::with_capacity(6 + count * 14);
    push_u16(&mut grp, 0);
    push_u16(&mut grp, 1);
    push_u16(&mut grp, count as u16);

    for i in 0..count {
        let base = 6 + i * 16;
        let width = data[base];
        let height = data[base + 1];
        let colors = data[base + 2];
        let res = data[base + 3];
        let planes = u16::from_le_bytes([data[base + 4], data[base + 5]]);
        let bit_count = u16::from_le_bytes([data[base + 6], data[base + 7]]);
        let bytes_in_res = u32::from_le_bytes([data[base + 8], data[base + 9], data[base + 10], data[base + 11]]);
        let img_offset = u32::from_le_bytes([data[base + 12], data[base + 13], data[base + 14], data[base + 15]]) as usize;
        let end = img_offset + bytes_in_res as usize;
        if end > data.len() {
            return None;
        }
        blobs.push(data[img_offset..end].to_vec());

        grp.push(width);
        grp.push(height);
        grp.push(colors);
        grp.push(res);
        push_u16(&mut grp, planes);
        push_u16(&mut grp, bit_count);
        push_u32(&mut grp, bytes_in_res);
        push_u16(&mut grp, (i + 1) as u16); // nID matching RT_ICON IDs 1..=N
    }
    Some((blobs, grp))
}

fn push_dir_header(buf: &mut Vec<u8>, id_entries: u16) {
    push_u32(buf, 0); // Characteristics
    push_u32(buf, 0); // TimeDateStamp
    push_u16(buf, 0); // MajorVersion
    push_u16(buf, 0); // MinorVersion
    push_u16(buf, 0); // NumberOfNamedEntries
    push_u16(buf, id_entries); // NumberOfIdEntries
}

/// Build an x86_64 COFF object containing a valid 3-level `.rsrc` section.
fn build_coff_rsrc(tree: &BTreeMap<u16, BTreeMap<u16, (u16, Vec<u8>)>>) -> Vec<u8> {
    let mut rsrc = Vec::new();
    let mut relocs: Vec<u32> = Vec::new(); // offsets requiring IMAGE_REL_AMD64_ADDR32NB

    let type_count = tree.len() as u16;
    push_dir_header(&mut rsrc, type_count);
    let mut type_entry_offsets = Vec::with_capacity(tree.len());
    for &ty in tree.keys() {
        push_u32(&mut rsrc, ty as u32);
        type_entry_offsets.push(rsrc.len());
        push_u32(&mut rsrc, 0); // OffsetToData (with high bit 0x80000000)
    }

    let mut name_entry_offsets: Vec<(usize, usize)> = Vec::new(); // (offset_pos, leaf_idx)
    let mut leaves: Vec<(u16, Vec<u8>)> = Vec::new();

    for (ti, (_ty, names)) in tree.iter().enumerate() {
        let dir_off = rsrc.len() as u32;
        let p = type_entry_offsets[ti];
        rsrc[p..p + 4].copy_from_slice(&(dir_off | 0x8000_0000).to_le_bytes());

        push_dir_header(&mut rsrc, names.len() as u16);
        let mut local_offsets = Vec::with_capacity(names.len());
        for &name_id in names.keys() {
            push_u32(&mut rsrc, name_id as u32);
            local_offsets.push(rsrc.len());
            push_u32(&mut rsrc, 0);
        }

        for (ni, (_name_id, (lang_id, blob))) in names.iter().enumerate() {
            let lang_dir_off = rsrc.len() as u32;
            let lp = local_offsets[ni];
            rsrc[lp..lp + 4].copy_from_slice(&(lang_dir_off | 0x8000_0000).to_le_bytes());

            push_dir_header(&mut rsrc, 1);
            push_u32(&mut rsrc, *lang_id as u32);
            let data_entry_ptr_pos = rsrc.len();
            push_u32(&mut rsrc, 0);

            name_entry_offsets.push((data_entry_ptr_pos, leaves.len()));
            leaves.push((*lang_id, blob.clone()));
        }
    }

    // IMAGE_RESOURCE_DATA_ENTRY array
    let mut data_entry_addr_positions = Vec::with_capacity(leaves.len());
    for (li, &(data_ptr_pos, _)) in name_entry_offsets.iter().enumerate() {
        let entry_off = rsrc.len() as u32;
        rsrc[data_ptr_pos..data_ptr_pos + 4].copy_from_slice(&entry_off.to_le_bytes());

        let rva_pos = rsrc.len();
        push_u32(&mut rsrc, 0); // OffsetToData (relocated via ADDR32NB)
        push_u32(&mut rsrc, leaves[li].1.len() as u32); // Size
        push_u32(&mut rsrc, 0); // CodePage
        push_u32(&mut rsrc, 0); // Reserved
        data_entry_addr_positions.push(rva_pos);
    }

    // Raw resource payloads (8-byte aligned)
    for (li, (_lang, blob)) in leaves.iter().enumerate() {
        while rsrc.len() % 8 != 0 {
            rsrc.push(0);
        }
        let payload_off = rsrc.len() as u32;
        let rva_pos = data_entry_addr_positions[li];
        rsrc[rva_pos..rva_pos + 4].copy_from_slice(&payload_off.to_le_bytes());
        relocs.push(rva_pos as u32);
        rsrc.extend_from_slice(blob);
    }

    // Assemble x86_64 COFF object file:
    // - 20-byte COFF header
    // - 40-byte .rsrc section header
    // - raw .rsrc data
    // - 10-byte relocation entries (IMAGE_REL_AMD64_ADDR32NB = 3)
    // - 18-byte symbol table (1 section symbol for .rsrc)
    // - 4-byte empty string table
    let raw_data_ptr: u32 = 20 + 40;
    let reloc_ptr: u32 = raw_data_ptr + rsrc.len() as u32;
    let sym_ptr: u32 = reloc_ptr + (relocs.len() as u32) * 10;

    let mut obj = Vec::with_capacity(sym_ptr as usize + 18 + 4);

    // IMAGE_FILE_HEADER (20 bytes)
    push_u16(&mut obj, 0x8664); // IMAGE_FILE_MACHINE_AMD64
    push_u16(&mut obj, 1); // NumberOfSections
    push_u32(&mut obj, 0); // TimeDateStamp
    push_u32(&mut obj, sym_ptr); // PointerToSymbolTable
    push_u32(&mut obj, 1); // NumberOfSymbols
    push_u16(&mut obj, 0); // SizeOfOptionalHeader
    push_u16(&mut obj, 0); // Characteristics

    // IMAGE_SECTION_HEADER (40 bytes)
    obj.extend_from_slice(b".rsrc\0\0\0"); // Name (8)
    push_u32(&mut obj, 0); // VirtualSize
    push_u32(&mut obj, 0); // VirtualAddress
    push_u32(&mut obj, rsrc.len() as u32); // SizeOfRawData
    push_u32(&mut obj, raw_data_ptr); // PointerToRawData
    push_u32(&mut obj, reloc_ptr); // PointerToRelocations
    push_u32(&mut obj, 0); // PointerToLinenumbers
    push_u16(&mut obj, relocs.len() as u16); // NumberOfRelocations
    push_u16(&mut obj, 0); // NumberOfLinenumbers
    push_u32(&mut obj, 0x4030_0040); // INITIALIZED_DATA | READ | ALIGN_4BYTES

    // Section raw data
    obj.extend_from_slice(&rsrc);

    // Relocations (IMAGE_RELOCATION, 10 bytes each)
    for off in relocs {
        push_u32(&mut obj, off); // VirtualAddress (offset within .rsrc)
        push_u32(&mut obj, 0); // SymbolTableIndex = 0 (.rsrc section symbol)
        push_u16(&mut obj, 3); // IMAGE_REL_AMD64_ADDR32NB
    }

    // Symbol table entry (18 bytes) for `.rsrc` section
    obj.extend_from_slice(b".rsrc\0\0\0"); // ShortName
    push_u32(&mut obj, 0); // Value
    push_u16(&mut obj, 1); // SectionNumber (1-based)
    push_u16(&mut obj, 0); // Type
    obj.push(3); // StorageClass = IMAGE_SYM_CLASS_STATIC
    obj.push(0); // NumberOfAuxSymbols

    // Empty string table (size = 4)
    push_u32(&mut obj, 4);

    obj
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/tryvoga.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    let mut tree: BTreeMap<u16, BTreeMap<u16, (u16, Vec<u8>)>> = BTreeMap::new();

    // RT_VERSION (CompanyName = "Kawoman", FileDescription = "Віджет Тривога")
    tree.entry(RT_VERSION)
        .or_default()
        .insert(1, (LANG_EN_US, build_version_info()));

    // RT_ICON + RT_GROUP_ICON
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_path = manifest_dir.join("assets").join("tryvoga.ico");
    if let Some((blobs, grp)) = read_ico(&ico_path) {
        let icon_map = tree.entry(RT_ICON).or_default();
        for (i, blob) in blobs.into_iter().enumerate() {
            icon_map.insert((i + 1) as u16, (LANG_EN_US, blob));
        }
        tree.entry(RT_GROUP_ICON)
            .or_default()
            .insert(1, (LANG_EN_US, grp));
    }

    let obj = build_coff_rsrc(&tree);
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj_path = out_dir.join("tryvoga_res.o");
    fs::write(&obj_path, obj).expect("failed to write tryvoga_res.o");

    println!("cargo:rustc-link-arg-bin=tryvoga_widget={}", obj_path.display());
}
