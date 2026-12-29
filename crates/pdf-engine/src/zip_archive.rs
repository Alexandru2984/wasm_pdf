use std::collections::BTreeSet;
use std::io::Write;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use serde::{Deserialize, Serialize};

use crate::extract_images::crc32_update;
use crate::{Error, MAX_INPUT_BYTES, Result};

/// Maximum number of files allowed in a single ZIP archive.
pub const MAX_ZIP_ENTRIES: usize = 512;

const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
const END_OF_CENTRAL_DIR_SIG: u32 = 0x0605_4b50;
const VERSION_NEEDED: u16 = 20; // PKZIP 2.0 (Deflate + Store)
const UTF8_FLAG: u16 = 1 << 11;
const METHOD_STORE: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

/// Single file entry to package inside a PKZIP archive.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ZipFileEntry {
    pub name: String,
    pub bytes: Vec<u8>,
}

struct CentralRecord {
    name: Vec<u8>,
    method: u16,
    crc32: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    local_header_offset: u32,
}

/// Package one or more files into a standard PKZIP archive.
///
/// Already-compressed formats (`.jpg`, `.jpeg`, `.png`, `.zip`) use `STORE`
/// directly to avoid wasting CPU; other entries use raw `DEFLATE` only when it
/// shrinks the payload. Entry names are sanitized against path traversal and
/// deduplicated automatically.
///
/// # Errors
///
/// Returns an error if `entries` is empty, exceeds [`MAX_ZIP_ENTRIES`], or the
/// aggregate input exceeds [`MAX_INPUT_BYTES`].
pub fn create_zip(entries: &[ZipFileEntry]) -> Result<Vec<u8>> {
    if entries.is_empty() {
        return Err(Error::InvalidZip {
            reason: "at least one file is required to create a ZIP archive".to_owned(),
        });
    }
    if entries.len() > MAX_ZIP_ENTRIES {
        return Err(Error::InvalidZip {
            reason: format!("ZIP archive accepts at most {MAX_ZIP_ENTRIES} files"),
        });
    }

    let mut total_input = 0_usize;
    for entry in entries {
        total_input = total_input
            .checked_add(entry.bytes.len())
            .ok_or(Error::InputTooLarge {
                max_bytes: MAX_INPUT_BYTES,
            })?;
        if total_input > MAX_INPUT_BYTES {
            return Err(Error::InputTooLarge {
                max_bytes: MAX_INPUT_BYTES,
            });
        }
    }

    let mut used_names = BTreeSet::new();
    let mut records = Vec::with_capacity(entries.len());
    let mut archive = Vec::with_capacity(total_input.saturating_add(entries.len() * 128));

    for (index, entry) in entries.iter().enumerate() {
        let safe_name = unique_safe_name(&entry.name, index + 1, &mut used_names);
        let name_bytes = safe_name.as_bytes();
        let name_len = u16::try_from(name_bytes.len()).map_err(|_| Error::InvalidZip {
            reason: "file name is too long for ZIP header".to_owned(),
        })?;
        let uncompressed_size =
            u32::try_from(entry.bytes.len()).map_err(|_| Error::InvalidZip {
                reason: "file exceeds 4 GiB ZIP32 limit".to_owned(),
            })?;
        let local_header_offset = u32::try_from(archive.len()).map_err(|_| Error::InvalidZip {
            reason: "archive exceeds 4 GiB ZIP32 offset limit".to_owned(),
        })?;

        let crc32 = !crc32_update(0xFFFF_FFFF, &entry.bytes);
        let (method, compressed_buf) = compress_entry(&safe_name, &entry.bytes)?;
        let payload = compressed_buf.as_deref().unwrap_or(&entry.bytes);
        let compressed_size = u32::try_from(payload.len()).map_err(|_| Error::InvalidZip {
            reason: "compressed payload exceeds 4 GiB ZIP32 limit".to_owned(),
        })?;

        // Local File Header (30 bytes + filename)
        archive.extend_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
        archive.extend_from_slice(&VERSION_NEEDED.to_le_bytes());
        archive.extend_from_slice(&UTF8_FLAG.to_le_bytes());
        archive.extend_from_slice(&method.to_le_bytes());
        archive.extend_from_slice(&0_u16.to_le_bytes()); // DOS time
        archive.extend_from_slice(&0x0021_u16.to_le_bytes()); // DOS date: 1980-01-01
        archive.extend_from_slice(&crc32.to_le_bytes());
        archive.extend_from_slice(&compressed_size.to_le_bytes());
        archive.extend_from_slice(&uncompressed_size.to_le_bytes());
        archive.extend_from_slice(&name_len.to_le_bytes());
        archive.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        archive.extend_from_slice(name_bytes);
        archive.extend_from_slice(payload);

        records.push(CentralRecord {
            name: name_bytes.to_vec(),
            method,
            crc32,
            compressed_size,
            uncompressed_size,
            local_header_offset,
        });
    }

    let central_dir_offset = u32::try_from(archive.len()).map_err(|_| Error::InvalidZip {
        reason: "archive exceeds 4 GiB ZIP32 central directory limit".to_owned(),
    })?;
    write_central_directory(&mut archive, &records, central_dir_offset)?;

    Ok(archive)
}

fn write_central_directory(
    archive: &mut Vec<u8>,
    records: &[CentralRecord],
    central_dir_offset: u32,
) -> Result<()> {
    for record in records {
        let name_len = u16::try_from(record.name.len()).map_err(|_| Error::InvalidZip {
            reason: "file name is too long for central directory".to_owned(),
        })?;
        archive.extend_from_slice(&CENTRAL_DIR_HEADER_SIG.to_le_bytes());
        archive.extend_from_slice(&VERSION_NEEDED.to_le_bytes()); // version made by
        archive.extend_from_slice(&VERSION_NEEDED.to_le_bytes()); // version needed
        archive.extend_from_slice(&UTF8_FLAG.to_le_bytes());
        archive.extend_from_slice(&record.method.to_le_bytes());
        archive.extend_from_slice(&0_u16.to_le_bytes()); // DOS time
        archive.extend_from_slice(&0x0021_u16.to_le_bytes()); // DOS date
        archive.extend_from_slice(&record.crc32.to_le_bytes());
        archive.extend_from_slice(&record.compressed_size.to_le_bytes());
        archive.extend_from_slice(&record.uncompressed_size.to_le_bytes());
        archive.extend_from_slice(&name_len.to_le_bytes());
        archive.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        archive.extend_from_slice(&0_u16.to_le_bytes()); // comment len
        archive.extend_from_slice(&0_u16.to_le_bytes()); // disk number start
        archive.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
        archive.extend_from_slice(&0_u32.to_le_bytes()); // external attrs
        archive.extend_from_slice(&record.local_header_offset.to_le_bytes());
        archive.extend_from_slice(&record.name);
    }

    let central_dir_size =
        u32::try_from(archive.len() - central_dir_offset as usize).map_err(|_| {
            Error::InvalidZip {
                reason: "central directory exceeds 4 GiB ZIP32 limit".to_owned(),
            }
        })?;
    let entry_count = u16::try_from(records.len()).map_err(|_| Error::InvalidZip {
        reason: "too many entries for ZIP32 archive".to_owned(),
    })?;

    // End of Central Directory Record (22 bytes)
    archive.extend_from_slice(&END_OF_CENTRAL_DIR_SIG.to_le_bytes());
    archive.extend_from_slice(&0_u16.to_le_bytes()); // disk number
    archive.extend_from_slice(&0_u16.to_le_bytes()); // central dir start disk
    archive.extend_from_slice(&entry_count.to_le_bytes());
    archive.extend_from_slice(&entry_count.to_le_bytes());
    archive.extend_from_slice(&central_dir_size.to_le_bytes());
    archive.extend_from_slice(&central_dir_offset.to_le_bytes());
    archive.extend_from_slice(&0_u16.to_le_bytes()); // comment len
    Ok(())
}

fn compress_entry(name: &str, bytes: &[u8]) -> Result<(u16, Option<Vec<u8>>)> {
    let already_compressed = std::path::Path::new(name)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("zip")
        });
    if already_compressed || bytes.len() < 64 {
        return Ok((METHOD_STORE, None));
    }

    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(bytes)
        .map_err(|error| Error::WriteFailed(format!("ZIP deflate failed: {error}")))?;
    let deflated = encoder
        .finish()
        .map_err(|error| Error::WriteFailed(format!("ZIP deflate finish failed: {error}")))?;

    if deflated.len() < bytes.len() {
        Ok((METHOD_DEFLATE, Some(deflated)))
    } else {
        Ok((METHOD_STORE, None))
    }
}

fn unique_safe_name(raw: &str, fallback_index: usize, used: &mut BTreeSet<String>) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|ch| !ch.is_control() && *ch != '/' && *ch != '\\' && *ch != ':')
        .collect::<String>();
    let cleaned = base.trim().trim_matches('.');
    let initial = if cleaned.is_empty() {
        format!("file-{fallback_index}.bin")
    } else {
        cleaned.chars().take(180).collect::<String>()
    };

    if used.insert(initial.clone()) {
        return initial;
    }

    let (stem, ext) = match initial.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (initial.as_str(), None),
    };
    let mut suffix = 2_usize;
    loop {
        let candidate = match ext {
            Some(e) => format!("{stem}-{suffix}.{e}"),
            None => format!("{stem}-{suffix}"),
        };
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}
