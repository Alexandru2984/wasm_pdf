use lopdf::{Dictionary, Object, StringFormat};
use serde::{Deserialize, Serialize};

use crate::{Error, Result, load_document, save_document, validate_input_size};

const MAX_FIELD_CHARS: usize = 1_024;

/// Metadata fields applied to a PDF trailer `/Info` dictionary.
///
/// `None` leaves an existing entry unchanged, `Some("")` (or whitespace-only)
/// clears that entry, and `Some(non_empty)` writes the trimmed value using
/// PDF ASCII literal or UTF-16BE (with BOM) encoding for full Unicode support.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct MetadataUpdate {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
    #[serde(default)]
    pub clear_xmp: bool,
}

/// Update PDF trailer `/Info` metadata and optionally remove catalog XMP
/// `/Metadata`.
///
/// # Errors
///
/// Returns an error for invalid field content, oversized input, malformed or
/// encrypted PDF, or serialization failure.
pub fn update_metadata(document: &[u8], update: &MetadataUpdate) -> Result<Vec<u8>> {
    validate_update(update)?;
    validate_input_size([document])?;

    let mut output = load_document(document, 0)?;
    let existing_id = output
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|object| object.as_reference().ok());
    let mut info = output
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|object| output.dereference(object).ok())
        .and_then(|(_, object)| object.as_dict().ok())
        .cloned()
        .unwrap_or_default();

    apply_field(&mut info, b"Title", update.title.as_deref());
    apply_field(&mut info, b"Author", update.author.as_deref());
    apply_field(&mut info, b"Subject", update.subject.as_deref());
    apply_field(&mut info, b"Keywords", update.keywords.as_deref());
    apply_field(&mut info, b"Creator", update.creator.as_deref());
    apply_field(&mut info, b"Producer", update.producer.as_deref());

    if info.is_empty() {
        output.trailer.remove(b"Info");
    } else if let Some(id) = existing_id {
        output.objects.insert(id, Object::Dictionary(info));
    } else {
        let info_id = output.add_object(info);
        output.trailer.set("Info", info_id);
    }

    if update.clear_xmp
        && let Ok(catalog) = output.catalog_mut()
    {
        catalog.remove(b"Metadata");
    }

    output.prune_objects();
    output.renumber_objects();
    save_document(&mut output)
}

fn validate_update(update: &MetadataUpdate) -> Result<()> {
    for (label, value) in [
        ("title", update.title.as_deref()),
        ("author", update.author.as_deref()),
        ("subject", update.subject.as_deref()),
        ("keywords", update.keywords.as_deref()),
        ("creator", update.creator.as_deref()),
        ("producer", update.producer.as_deref()),
    ] {
        let Some(text) = value else {
            continue;
        };
        if text.chars().count() > MAX_FIELD_CHARS {
            return Err(Error::InvalidMetadata {
                reason: format!("{label} exceeds the {MAX_FIELD_CHARS} character limit"),
            });
        }
        if text.chars().any(|character| character == '\0') {
            return Err(Error::InvalidMetadata {
                reason: format!("{label} must not contain NUL bytes"),
            });
        }
    }
    Ok(())
}

fn apply_field(info: &mut Dictionary, key: &[u8], value: Option<&str>) {
    let Some(raw) = value else {
        return;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        info.remove(key);
    } else {
        info.set(key, encode_pdf_text_string(trimmed));
    }
}

fn encode_pdf_text_string(text: &str) -> Object {
    if text
        .bytes()
        .all(|byte| matches!(byte, b'\t' | b'\n' | b'\r' | 0x20..=0x7E))
    {
        Object::string_literal(text.as_bytes())
    } else {
        let mut bytes = Vec::with_capacity(2 + text.len() * 2);
        bytes.extend_from_slice(&[0xFE, 0xFF]);
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        Object::String(bytes, StringFormat::Hexadecimal)
    }
}
