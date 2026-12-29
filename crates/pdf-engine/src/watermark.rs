use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, dictionary};
use serde::{Deserialize, Serialize};

use crate::page_tree::{materialize_page_attributes, selected_pages};
use crate::ttf_subset::{embed_subset_font, validate_unicode_text};
use crate::{Error, PageRange, Result, load_document, save_document, validate_input_size};

const FONT_NAME_PREFIX: &str = "PdfEditorWatermarkFont";
const STATE_NAME_PREFIX: &str = "PdfEditorWatermarkState";
const MAX_WATERMARK_CHARS: usize = 256;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WatermarkOptions {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub font_size: f32,
    pub rotation_degrees: f32,
    pub opacity: f32,
}

/// Append a visible text watermark to selected pages.
///
/// Pure printable ASCII uses the lightweight standard Helvetica Type1 font.
/// Any text containing non-ASCII Unicode characters (such as Romanian
/// diacritics `ă, â, î, ș, ț`, European scripts, Greek, Cyrillic, or symbols)
/// embeds a dynamically glyph-subsetted TrueType `Type0`/`CIDFontType2` font
/// with a `ToUnicode` `CMap` so rendering and text extraction remain faithful.
///
/// # Errors
///
/// Returns an error for invalid options/ranges, unsupported codepoints,
/// incompatible page resources, oversized input, malformed or encrypted PDF,
/// or serialization failure.
pub fn watermark(
    document: &[u8],
    ranges: &[PageRange],
    options: &WatermarkOptions,
) -> Result<Vec<u8>> {
    validate_options(options)?;
    validate_input_size([document])?;

    let mut output = load_document(document, 0)?;
    let pages = output.get_pages();
    let page_count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let selected = selected_pages(ranges, page_count)?;

    let (font_id, encoded_text) = if is_printable_ascii(&options.text) {
        let id = output.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        });
        (id, Object::string_literal(options.text.as_bytes()))
    } else {
        let embedded = embed_subset_font(&mut output, [options.text.as_str()])?;
        (embedded.font_id, embedded.encode_text(&options.text))
    };

    let graphics_state_id = output.add_object(dictionary! {
        "Type" => "ExtGState",
        "ca" => options.opacity,
        "CA" => options.opacity,
        "BM" => "Normal",
    });

    for page_number in selected {
        let page_id = pages
            .get(&page_number)
            .copied()
            .ok_or_else(|| Error::InvalidPage {
                page_number,
                reason: "page is missing from the page tree".to_owned(),
            })?;
        let page = output
            .get_dictionary(page_id)
            .map_err(|error| Error::InvalidPage {
                page_number,
                reason: error.to_string(),
            })?;
        let mut page = materialize_page_attributes(&output, page);
        let mut resources = resolved_dictionary(&output, page.get(b"Resources").ok());
        let mut fonts = resolved_dictionary(&output, resources.get(b"Font").ok());
        let mut states = resolved_dictionary(&output, resources.get(b"ExtGState").ok());
        let font_name = unique_name(&fonts, FONT_NAME_PREFIX);
        let state_name = unique_name(&states, STATE_NAME_PREFIX);
        fonts.set(font_name.as_bytes(), font_id);
        states.set(state_name.as_bytes(), graphics_state_id);
        resources.set("Font", fonts);
        resources.set("ExtGState", states);
        page.set("Resources", resources);
        output.objects.insert(page_id, Object::Dictionary(page));

        let radians = options.rotation_degrees.to_radians();
        let cosine = radians.cos();
        let sine = radians.sin();
        let content = Content {
            operations: vec![
                Operation::new("q", vec![]),
                Operation::new("gs", vec![Object::Name(state_name.into_bytes())]),
                Operation::new("rg", vec![0.35.into(), 0.35.into(), 0.35.into()]),
                Operation::new("BT", vec![]),
                Operation::new(
                    "Tf",
                    vec![
                        Object::Name(font_name.into_bytes()),
                        options.font_size.into(),
                    ],
                ),
                Operation::new(
                    "Tm",
                    vec![
                        cosine.into(),
                        sine.into(),
                        (-sine).into(),
                        cosine.into(),
                        options.x.into(),
                        options.y.into(),
                    ],
                ),
                Operation::new("Tj", vec![encoded_text.clone()]),
                Operation::new("ET", vec![]),
                Operation::new("Q", vec![]),
            ],
        }
        .encode()
        .map_err(|error| Error::WriteFailed(format!("could not encode watermark: {error}")))?;
        output
            .add_page_contents(page_id, content)
            .map_err(|error| Error::InvalidPage {
                page_number,
                reason: format!("could not append watermark content: {error}"),
            })?;
    }

    save_document(&mut output)
}

pub(crate) fn is_printable_ascii(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte == b' ' || byte.is_ascii_graphic())
}

fn validate_options(options: &WatermarkOptions) -> Result<()> {
    let char_count = options.text.chars().count();
    if char_count == 0 || char_count > MAX_WATERMARK_CHARS {
        return Err(Error::InvalidWatermark {
            reason: format!("text must contain between 1 and {MAX_WATERMARK_CHARS} characters"),
        });
    }
    if !is_printable_ascii(&options.text) {
        validate_unicode_text(&options.text)?;
    }
    if !options.x.is_finite()
        || !options.y.is_finite()
        || !options.font_size.is_finite()
        || !options.rotation_degrees.is_finite()
        || !options.opacity.is_finite()
    {
        return Err(Error::InvalidWatermark {
            reason: "numeric options must be finite".to_owned(),
        });
    }
    if !(1.0..=500.0).contains(&options.font_size) {
        return Err(Error::InvalidWatermark {
            reason: "font size must be between 1 and 500 points".to_owned(),
        });
    }
    if !(0.0 < options.opacity && options.opacity <= 1.0) {
        return Err(Error::InvalidWatermark {
            reason: "opacity must be greater than 0 and at most 1".to_owned(),
        });
    }
    Ok(())
}

pub(crate) fn resolved_dictionary(document: &Document, value: Option<&Object>) -> Dictionary {
    value
        .and_then(|object| document.dereference(object).ok())
        .and_then(|(_, object)| object.as_dict().ok())
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn unique_name(dictionary: &Dictionary, prefix: &str) -> String {
    if !dictionary.has(prefix.as_bytes()) {
        return prefix.to_owned();
    }
    for suffix in 1_u16..=u16::MAX {
        let candidate = format!("{prefix}{suffix}");
        if !dictionary.has(candidate.as_bytes()) {
            return candidate;
        }
    }
    format!("{prefix}Unique")
}
