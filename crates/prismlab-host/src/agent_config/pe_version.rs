//! Read the PE RT_VERSION resource without executing the native Agent or Win32 FFI.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn read(file: &mut File, offset: u64, size: usize) -> Option<Vec<u8>> {
    if size > 256 * 1024 || offset.checked_add(size as u64)? > file.metadata().ok()?.len() {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = vec![0; size];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// Verify the fixed PE headers without trusting a filename or launching the
/// file. A version resource is optional; the PE image structure is the proof
/// used to distinguish an executable from an arbitrary same-named file.
pub(crate) fn is_pe_executable(path: &Path) -> bool {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return false;
    }
    let Some(mut file) = File::open(path).ok() else {
        return false;
    };
    let Some(dos) = read(&mut file, 0, 64) else {
        return false;
    };
    if dos.get(..2) != Some(&b"MZ"[..]) {
        return false;
    }
    let Some(pe_offset) = u32_at(&dos, 60).map(u64::from) else {
        return false;
    };
    if pe_offset > 1024 * 1024 {
        return false;
    }
    let Some(header) = read(&mut file, pe_offset, 24) else {
        return false;
    };
    if header.get(..4) != Some(&b"PE\0\0"[..]) {
        return false;
    }
    let Some(section_count) = u16_at(&header, 6) else {
        return false;
    };
    let Some(optional_size) = u16_at(&header, 20).map(usize::from) else {
        return false;
    };
    if section_count == 0 || section_count > 96 || !(2..=4096).contains(&optional_size) {
        return false;
    }
    let Some(optional) = read(&mut file, pe_offset + 24, optional_size) else {
        return false;
    };
    matches!(u16_at(&optional, 0), Some(0x10b | 0x20b))
}

pub(crate) fn version(path: &Path) -> Option<String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let dos = read(&mut file, 0, 64)?;
    if dos.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(&dos, 60)? as u64;
    if pe > 1024 * 1024 {
        return None;
    }
    let header = read(&mut file, pe, 24)?;
    if header.get(..4)? != b"PE\0\0" {
        return None;
    }
    let count = u16_at(&header, 6)? as usize;
    let optional_size = u16_at(&header, 20)? as usize;
    if count > 96 || optional_size > 4096 {
        return None;
    }
    let optional = read(&mut file, pe + 24, optional_size)?;
    let directory = match u16_at(&optional, 0)? {
        0x20b => 112,
        0x10b => 96,
        _ => return None,
    };
    let resource_rva = u32_at(&optional, directory + 16)?;
    let resource_size = u32_at(&optional, directory + 20)? as usize;
    let sections = read(&mut file, pe + 24 + optional_size as u64, count * 40)?;
    let location = |rva: u32, size: usize| -> Option<u64> {
        sections.chunks_exact(40).find_map(|section| {
            let relative = rva.checked_sub(u32_at(section, 12)?)?;
            let raw_size = u32_at(section, 16)? as usize;
            if (relative as usize).checked_add(size)? > raw_size {
                return None;
            }
            Some(u32_at(section, 20)? as u64 + relative as u64)
        })
    };
    let base = location(resource_rva, resource_size)?;
    let resource = read(&mut file, base, resource_size)?;
    let mut directory_offset = 0usize;
    let mut data_offset = None;
    for depth in 0..3 {
        let entries = u16_at(&resource, directory_offset + 12)? as usize
            + u16_at(&resource, directory_offset + 14)? as usize;
        if entries > 256 {
            return None;
        }
        let mut target = None;
        for index in 0..entries {
            let entry = directory_offset.checked_add(16 + index * 8)?;
            let name = u32_at(&resource, entry)?;
            if depth == 0 && name != 16 {
                continue;
            } // RT_VERSION
            target = Some(u32_at(&resource, entry + 4)?);
            break;
        }
        let target = target?;
        if target & 0x8000_0000 == 0 {
            data_offset = Some(target as usize);
            break;
        }
        directory_offset = (target & 0x7fff_ffff) as usize;
    }
    let data = data_offset?;
    let rva = u32_at(&resource, data)?;
    let size = u32_at(&resource, data + 4)? as usize;
    let version_offset = location(rva, size)?;
    let value = read(&mut file, version_offset, size)?;
    // VS_VERSION_INFO has a UTF-16 key followed by aligned VS_FIXEDFILEINFO.
    let key = "VS_VERSION_INFO\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    if value.get(6..6 + key.len())? != key {
        return None;
    }
    let fixed = (6 + key.len() + 3) & !3;
    if u32_at(&value, fixed)? != 0xfeef_04bd {
        return None;
    }
    let high = u32_at(&value, fixed + 8)?;
    let low = u32_at(&value, fixed + 12)?;
    Some(format!("{}.{}.{}", high >> 16, high & 0xffff, low >> 16))
}
