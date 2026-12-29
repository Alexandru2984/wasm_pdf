use std::collections::BTreeSet;
use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use serde::{Deserialize, Serialize};

use crate::page_tree::{materialize_page_attributes, selected_pages};
use crate::watermark::resolved_dictionary;
use crate::{Error, PageRange, Result, load_document, validate_input_size};

const MAX_EXTRACTED_IMAGES: usize = 256;
const MAX_TOTAL_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
const MAX_IMAGE_PIXELS: usize = 64_000_000;
const MAX_FORM_DEPTH: usize = 8;

/// Single image extracted from a PDF document.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ExtractedImage {
    pub name: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub page_number: u32,
    pub bytes: Vec<u8>,
}

/// Extract embedded JPEG and PNG-compatible (`DeviceRGB`/`DeviceGray`, with
/// optional `/SMask` alpha) images from selected pages without uploading data.
///
/// Shared image objects referenced on multiple pages are deduplicated by
/// `ObjectId`. An empty `ranges` slice inspects all pages.
///
/// # Errors
///
/// Returns an error for invalid page ranges, oversized input, malformed or
/// encrypted PDF, or when no extractable images are found.
pub fn extract_images(document: &[u8], ranges: &[PageRange]) -> Result<Vec<ExtractedImage>> {
    validate_input_size([document])?;
    let source = load_document(document, 0)?;
    let pages = source.get_pages();
    let page_count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let selected = selected_pages(ranges, page_count)?;

    let mut seen_ids = BTreeSet::<ObjectId>::new();
    let mut extracted = Vec::new();
    let mut total_bytes = 0_usize;

    for page_number in selected {
        let Some(&page_id) = pages.get(&page_number) else {
            continue;
        };
        let Ok(page) = source.get_dictionary(page_id) else {
            continue;
        };
        let materialized = materialize_page_attributes(&source, page);
        let resources = resolved_dictionary(&source, materialized.get(b"Resources").ok());
        collect_from_resources(
            &source,
            &resources,
            page_number,
            0,
            &mut seen_ids,
            &mut extracted,
            &mut total_bytes,
        )?;
    }

    if extracted.is_empty() {
        return Err(Error::NoExtractableImages);
    }
    Ok(extracted)
}

fn collect_from_resources(
    document: &Document,
    resources: &Dictionary,
    page_number: u32,
    depth: usize,
    seen_ids: &mut BTreeSet<ObjectId>,
    extracted: &mut Vec<ExtractedImage>,
    total_bytes: &mut usize,
) -> Result<()> {
    if depth > MAX_FORM_DEPTH || extracted.len() >= MAX_EXTRACTED_IMAGES {
        return Ok(());
    }
    let xobjects = resolved_dictionary(document, resources.get(b"XObject").ok());
    for (_, value) in &xobjects {
        if extracted.len() >= MAX_EXTRACTED_IMAGES {
            break;
        }
        let Ok((object_id, Object::Stream(stream))) = document.dereference(value) else {
            continue;
        };
        if let Some(id) = object_id
            && !seen_ids.insert(id)
        {
            continue;
        }
        let subtype = stream
            .dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .unwrap_or_default();
        if subtype == b"Form" {
            let nested = resolved_dictionary(document, stream.dict.get(b"Resources").ok());
            collect_from_resources(
                document,
                &nested,
                page_number,
                depth + 1,
                seen_ids,
                extracted,
                total_bytes,
            )?;
            continue;
        }
        if subtype != b"Image" {
            continue;
        }
        if let Some(image) = decode_pdf_image(document, stream, page_number, extracted.len() + 1) {
            *total_bytes = total_bytes.saturating_add(image.bytes.len());
            if *total_bytes > MAX_TOTAL_OUTPUT_BYTES {
                return Err(Error::InputTooLarge {
                    max_bytes: MAX_TOTAL_OUTPUT_BYTES,
                });
            }
            extracted.push(image);
        }
    }
    Ok(())
}

fn decode_pdf_image(
    document: &Document,
    stream: &Stream,
    page_number: u32,
    ordinal: usize,
) -> Option<ExtractedImage> {
    let width = u32::try_from(stream.dict.get(b"Width").ok()?.as_i64().ok()?).ok()?;
    let height = u32::try_from(stream.dict.get(b"Height").ok()?.as_i64().ok()?).ok()?;
    if width == 0
        || height == 0
        || (width as usize).saturating_mul(height as usize) > MAX_IMAGE_PIXELS
    {
        return None;
    }

    let filters = stream_filters(document, &stream.dict);
    if filters.len() == 1 && filters[0] == b"DCTDecode" {
        return Some(ExtractedImage {
            name: format!("image-p{page_number}-{ordinal}.jpg"),
            mime_type: "image/jpeg".to_owned(),
            width,
            height,
            page_number,
            bytes: stream.content.clone(),
        });
    }

    // Export uncompressed or Flate-encoded 8-bit DeviceRGB / DeviceGray as PNG.
    let supported_filter =
        filters.is_empty() || (filters.len() == 1 && filters[0] == b"FlateDecode");
    if !supported_filter {
        return None;
    }
    let bpc = stream
        .dict
        .get(b"BitsPerComponent")
        .ok()
        .and_then(|obj| obj.as_i64().ok())
        .unwrap_or(8);
    if bpc != 8 {
        return None;
    }
    let color_space = stream
        .dict
        .get(b"ColorSpace")
        .ok()
        .and_then(|obj| document.dereference(obj).ok())
        .and_then(|(_, obj)| obj.as_name().ok())?;
    let channels = match color_space {
        b"DeviceGray" => 1_usize,
        b"DeviceRGB" => 3_usize,
        _ => return None,
    };

    let pixels = stream.decompressed_content().ok()?;
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    if pixels.len() != pixel_count.checked_mul(channels)? {
        return None;
    }

    let alpha = read_smask(document, stream, width, height);
    let png_bytes = encode_png(width, height, channels, &pixels, alpha.as_deref()).ok()?;

    Some(ExtractedImage {
        name: format!("image-p{page_number}-{ordinal}.png"),
        mime_type: "image/png".to_owned(),
        width,
        height,
        page_number,
        bytes: png_bytes,
    })
}

fn read_smask(document: &Document, stream: &Stream, width: u32, height: u32) -> Option<Vec<u8>> {
    let smask_obj = stream.dict.get(b"SMask").ok()?;
    let (_, Object::Stream(mask)) = document.dereference(smask_obj).ok()? else {
        return None;
    };
    let mw = u32::try_from(mask.dict.get(b"Width").ok()?.as_i64().ok()?).ok()?;
    let mh = u32::try_from(mask.dict.get(b"Height").ok()?.as_i64().ok()?).ok()?;
    if mw != width || mh != height {
        return None;
    }
    let bytes = mask.decompressed_content().ok()?;
    let expected = (width as usize).checked_mul(height as usize)?;
    (bytes.len() == expected).then_some(bytes)
}

fn stream_filters(document: &Document, dict: &Dictionary) -> Vec<Vec<u8>> {
    let Ok(filter_obj) = dict.get(b"Filter") else {
        return Vec::new();
    };
    let Ok((_, resolved)) = document.dereference(filter_obj) else {
        return Vec::new();
    };
    match resolved {
        Object::Name(name) => vec![name.clone()],
        Object::Array(items) => items
            .iter()
            .filter_map(|item| item.as_name().ok().map(<[u8]>::to_vec))
            .collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn encode_png(
    width: u32,
    height: u32,
    channels: usize,
    pixels: &[u8],
    alpha: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let (color_type, out_channels) = match (channels, alpha.is_some()) {
        (1, false) => (0_u8, 1_usize),
        (3, false) => (2_u8, 3_usize),
        (1, true) => (4_u8, 2_usize),
        (3, true) => (6_u8, 4_usize),
        _ => {
            return Err(Error::WriteFailed(
                "unsupported PNG channel configuration".to_owned(),
            ));
        }
    };

    let row_pixels = width as usize;
    let mut scanlines = Vec::with_capacity((height as usize) * (row_pixels * out_channels + 1));
    for row in 0..height as usize {
        scanlines.push(0); // Filter type 0 (None)
        let pixel_row_start = row * row_pixels;
        if let Some(alpha_bytes) = alpha {
            for col in 0..row_pixels {
                let p = pixel_row_start + col;
                scanlines.extend_from_slice(&pixels[p * channels..(p + 1) * channels]);
                scanlines.push(alpha_bytes[p]);
            }
        } else {
            let byte_start = pixel_row_start * channels;
            scanlines.extend_from_slice(&pixels[byte_start..byte_start + row_pixels * channels]);
        }
    }

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&scanlines)
        .map_err(|error| Error::WriteFailed(format!("PNG zlib write failed: {error}")))?;
    let compressed = encoder
        .finish()
        .map_err(|error| Error::WriteFailed(format!("PNG zlib finish failed: {error}")))?;

    let mut out = Vec::with_capacity(compressed.len() + 64);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, color_type, 0, 0, 0]);
    write_png_chunk(&mut out, *b"IHDR", &ihdr)?;
    write_png_chunk(&mut out, *b"IDAT", &compressed)?;
    write_png_chunk(&mut out, *b"IEND", &[])?;
    Ok(out)
}

fn write_png_chunk(out: &mut Vec<u8>, tag: [u8; 4], data: &[u8]) -> Result<()> {
    let len = u32::try_from(data.len())
        .map_err(|_| Error::WriteFailed("PNG chunk exceeded 4 GiB".to_owned()))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&tag);
    out.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFF_u32;
    crc = crc32_update(crc, &tag);
    crc = crc32_update(crc, data);
    out.extend_from_slice(&(!crc).to_be_bytes());
    Ok(())
}

pub(crate) fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}
