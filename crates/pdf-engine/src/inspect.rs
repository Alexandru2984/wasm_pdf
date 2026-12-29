use lopdf::{Document, Object, ObjectId};
use serde::{Deserialize, Serialize};

use crate::crop::object_rectangle;
use crate::page_tree::materialize_page_attributes;
use crate::{Error, PdfRect, Result, validate_input_size};

const MAX_METADATA_VALUE_CHARS: usize = 512;

/// Summary returned by [`inspect`] for fast client-side document previews.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct DocumentInfo {
    pub pdf_version: String,
    pub page_count: u32,
    pub file_size_bytes: usize,
    #[serde(default)]
    pub encrypted: bool,
    pub has_acroform: bool,
    pub widget_count: usize,
    pub pages: Vec<PageInfo>,
    pub metadata: DocumentMetadata,
}

/// Geometry and rotation details for a single PDF page.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PageInfo {
    pub number: u32,
    pub width: f32,
    pub height: f32,
    pub media_box: PdfRect,
    pub crop_box: Option<PdfRect>,
    pub rotation: i64,
}

/// Common fields extracted from the optional trailer `/Info` dictionary.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct DocumentMetadata {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
}

/// Inspect a PDF in memory without mutating or re-serializing it.
///
/// # Errors
///
/// Returns an error for oversized input, malformed or encrypted documents, or
/// invalid page dictionaries.
pub fn inspect(document: &[u8]) -> Result<DocumentInfo> {
    validate_input_size([document])?;
    let source = lopdf::Document::load_mem(document).map_err(|source| Error::InvalidPdf {
        input_index: 0,
        reason: source.to_string(),
    })?;
    let encrypted = source.is_encrypted() || source.was_encrypted();
    if source.is_encrypted() {
        return Ok(DocumentInfo {
            pdf_version: source.version.clone(),
            page_count: 0,
            file_size_bytes: document.len(),
            encrypted: true,
            has_acroform: false,
            widget_count: 0,
            pages: Vec::new(),
            metadata: DocumentMetadata::default(),
        });
    }
    let pages_map = source.get_pages();
    if pages_map.is_empty() {
        return Err(Error::EmptyPdf { input_index: 0 });
    }
    let page_count = u32::try_from(pages_map.len()).unwrap_or(u32::MAX);
    let has_acroform = source
        .catalog()
        .is_ok_and(|catalog| catalog.get(b"AcroForm").is_ok());
    let mut widget_count = 0usize;
    let mut pages = Vec::with_capacity(pages_map.len());

    for (page_number, page_id) in pages_map {
        let page_dict = source
            .get_dictionary(page_id)
            .map_err(|error| Error::InvalidPage {
                page_number,
                reason: error.to_string(),
            })?;
        let materialized = materialize_page_attributes(&source, page_dict);
        let media_box = materialized
            .get(b"MediaBox")
            .map_err(|error| Error::InvalidPage {
                page_number,
                reason: format!("MediaBox is missing: {error}"),
            })
            .and_then(|value| object_rectangle(&source, value, page_number))?;
        let crop_box = match materialized.get(b"CropBox") {
            Ok(value) => Some(object_rectangle(&source, value, page_number)?),
            Err(_) => None,
        };
        let rotation = materialized
            .get(b"Rotate")
            .ok()
            .and_then(|value| source.dereference(value).ok())
            .and_then(|(_, object)| object.as_i64().ok())
            .map_or(0, |angle| angle.rem_euclid(360));
        let visible = crop_box.unwrap_or(media_box);
        let raw_width = (visible.right - visible.left).max(0.0);
        let raw_height = (visible.top - visible.bottom).max(0.0);
        let (width, height) = if rotation % 180 == 90 {
            (raw_height, raw_width)
        } else {
            (raw_width, raw_height)
        };
        widget_count = widget_count.saturating_add(count_page_widgets(&source, page_id));
        pages.push(PageInfo {
            number: page_number,
            width,
            height,
            media_box,
            crop_box,
            rotation,
        });
    }

    Ok(DocumentInfo {
        pdf_version: source.version.clone(),
        page_count,
        file_size_bytes: document.len(),
        encrypted,
        has_acroform,
        widget_count,
        pages,
        metadata: read_metadata(&source),
    })
}

fn count_page_widgets(document: &Document, page_id: ObjectId) -> usize {
    let Ok(page) = document.get_dictionary(page_id) else {
        return 0;
    };
    let Ok(annots) = page.get(b"Annots") else {
        return 0;
    };
    let Ok((_, Object::Array(items))) = document.dereference(annots) else {
        return 0;
    };
    items
        .iter()
        .filter(|item| {
            document
                .dereference(item)
                .ok()
                .and_then(|(_, object)| object.as_dict().ok())
                .and_then(|dict| dict.get(b"Subtype").ok())
                .and_then(|subtype| subtype.as_name().ok())
                == Some(b"Widget")
        })
        .count()
}

fn read_metadata(document: &Document) -> DocumentMetadata {
    let Ok(info_object) = document.trailer.get(b"Info") else {
        return DocumentMetadata::default();
    };
    let Ok((_, Object::Dictionary(info))) = document.dereference(info_object) else {
        return DocumentMetadata::default();
    };

    DocumentMetadata {
        title: read_info_string(document, info, b"Title"),
        author: read_info_string(document, info, b"Author"),
        subject: read_info_string(document, info, b"Subject"),
        keywords: read_info_string(document, info, b"Keywords"),
        creator: read_info_string(document, info, b"Creator"),
        producer: read_info_string(document, info, b"Producer"),
    }
}

fn read_info_string(document: &Document, info: &lopdf::Dictionary, key: &[u8]) -> Option<String> {
    let raw = info.get(key).ok()?;
    let (_, resolved) = document.dereference(raw).ok()?;
    let bytes = resolved.as_str().ok()?;
    let decoded = if bytes.starts_with(&[0xFE, 0xFF]) {
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        String::from_utf16_lossy(&units)
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        text.to_owned()
    } else {
        bytes.iter().map(|byte| char::from(*byte)).collect()
    };
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MAX_METADATA_VALUE_CHARS).collect())
}
