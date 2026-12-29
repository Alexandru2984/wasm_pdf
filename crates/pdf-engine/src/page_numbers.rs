use lopdf::content::{Content, Operation};
use lopdf::{Object, dictionary};
use serde::{Deserialize, Serialize};

use crate::crop::object_rectangle;
use crate::page_tree::{materialize_page_attributes, selected_pages};
use crate::ttf_subset::{embed_subset_font, validate_unicode_text};
use crate::watermark::{is_printable_ascii, resolved_dictionary, unique_name};
use crate::{Error, PageRange, Result, load_document, save_document, validate_input_size};

const FONT_NAME_PREFIX: &str = "PdfEditorPageNumFont";
const STATE_NAME_PREFIX: &str = "PdfEditorPageNumState";
const MAX_TEMPLATE_CHARS: usize = 128;

/// Corner or edge placement for stamped page numbers.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PageNumberPosition {
    #[default]
    BottomCenter,
    BottomRight,
    BottomLeft,
    TopCenter,
    TopRight,
    TopLeft,
}

/// Options controlling page number stamping across selected pages.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PageNumberOptions {
    /// Text template supporting `{page}` and `{total}` placeholders.
    #[serde(default = "default_template")]
    pub template: String,
    #[serde(default)]
    pub position: PageNumberPosition,
    #[serde(default = "default_start_number")]
    pub start_number: u32,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default = "default_margin_pt")]
    pub margin_pt: f32,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
}

fn default_template() -> String {
    "{page} / {total}".to_owned()
}

const fn default_start_number() -> u32 {
    1
}

const fn default_font_size() -> f32 {
    11.0
}

const fn default_margin_pt() -> f32 {
    28.0
}

const fn default_opacity() -> f32 {
    0.85
}

impl Default for PageNumberOptions {
    fn default() -> Self {
        Self {
            template: default_template(),
            position: PageNumberPosition::BottomCenter,
            start_number: default_start_number(),
            font_size: default_font_size(),
            margin_pt: default_margin_pt(),
            opacity: default_opacity(),
        }
    }
}

/// Stamp formatted page numbers onto selected PDF pages.
///
/// An empty `ranges` slice selects all pages. Supports both ASCII and Unicode
/// templates (using the embedded subsetted TrueType font automatically when
/// non-ASCII characters such as Romanian diacritics are present).
///
/// # Errors
///
/// Returns an error for invalid options/ranges, unsupported codepoints,
/// oversized input, malformed or encrypted PDF, or serialization failure.
pub fn page_numbers(
    document: &[u8],
    ranges: &[PageRange],
    options: &PageNumberOptions,
) -> Result<Vec<u8>> {
    validate_options(options)?;
    validate_input_size([document])?;

    let mut output = load_document(document, 0)?;
    let pages = output.get_pages();
    let page_count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let selected = selected_pages(ranges, page_count)?;
    let total_display = options
        .start_number
        .saturating_add(page_count.saturating_sub(1));

    let labels = selected
        .iter()
        .map(|&page_number| {
            let display_number = options
                .start_number
                .saturating_add(page_number.saturating_sub(1));
            let text = options
                .template
                .replace("{page}", &display_number.to_string())
                .replace("{total}", &total_display.to_string());
            (page_number, text)
        })
        .collect::<Vec<_>>();

    let needs_unicode = labels.iter().any(|(_, text)| !is_printable_ascii(text));
    let unicode_font = if needs_unicode {
        Some(embed_subset_font(
            &mut output,
            labels.iter().map(|(_, text)| text.as_str()),
        )?)
    } else {
        None
    };

    let font_id = if let Some(ref embedded) = unicode_font {
        embedded.font_id
    } else {
        output.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        })
    };

    let graphics_state_id = output.add_object(dictionary! {
        "Type" => "ExtGState",
        "ca" => options.opacity,
        "CA" => options.opacity,
        "BM" => "Normal",
    });

    for (page_number, text) in labels {
        let page_id = pages
            .get(&page_number)
            .copied()
            .ok_or_else(|| Error::InvalidPage {
                page_number,
                reason: "page is missing from the page tree".to_owned(),
            })?;
        stamp_page(
            &mut output,
            page_id,
            page_number,
            &text,
            font_id,
            graphics_state_id,
            unicode_font.as_ref(),
            options,
        )?;
    }

    save_document(&mut output)
}

#[allow(clippy::too_many_arguments)]
fn stamp_page(
    output: &mut lopdf::Document,
    page_id: lopdf::ObjectId,
    page_number: u32,
    text: &str,
    font_id: lopdf::ObjectId,
    graphics_state_id: lopdf::ObjectId,
    unicode_font: Option<&crate::ttf_subset::EmbeddedUnicodeFont>,
    options: &PageNumberOptions,
) -> Result<()> {
    let page = output
        .get_dictionary(page_id)
        .map_err(|error| Error::InvalidPage {
            page_number,
            reason: error.to_string(),
        })?;
    let mut page = materialize_page_attributes(output, page);
    let box_obj = page
        .get(b"CropBox")
        .or_else(|_| page.get(b"MediaBox"))
        .map_err(|error| Error::InvalidPage {
            page_number,
            reason: format!("MediaBox is missing: {error}"),
        })?;
    let visible_box = object_rectangle(output, box_obj, page_number)?;

    let text_width = unicode_font.map_or_else(
        || estimate_helvetica_width(text, options.font_size),
        |embedded| embedded.measure_width(text, options.font_size),
    );
    let (x, y) = placement_coordinates(visible_box, text_width, options);

    let mut resources = resolved_dictionary(output, page.get(b"Resources").ok());
    let mut fonts = resolved_dictionary(output, resources.get(b"Font").ok());
    let mut states = resolved_dictionary(output, resources.get(b"ExtGState").ok());
    let font_name = unique_name(&fonts, FONT_NAME_PREFIX);
    let state_name = unique_name(&states, STATE_NAME_PREFIX);
    fonts.set(font_name.as_bytes(), font_id);
    states.set(state_name.as_bytes(), graphics_state_id);
    resources.set("Font", fonts);
    resources.set("ExtGState", states);
    page.set("Resources", resources);
    output.objects.insert(page_id, Object::Dictionary(page));

    let encoded = unicode_font.map_or_else(
        || Object::string_literal(text.as_bytes()),
        |embedded| embedded.encode_text(text),
    );
    let content = Content {
        operations: vec![
            Operation::new("q", vec![]),
            Operation::new("gs", vec![Object::Name(state_name.into_bytes())]),
            Operation::new("rg", vec![0.15.into(), 0.15.into(), 0.15.into()]),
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
                vec![1.into(), 0.into(), 0.into(), 1.into(), x.into(), y.into()],
            ),
            Operation::new("Tj", vec![encoded]),
            Operation::new("ET", vec![]),
            Operation::new("Q", vec![]),
        ],
    }
    .encode()
    .map_err(|error| Error::WriteFailed(format!("could not encode page number: {error}")))?;
    output
        .add_page_contents(page_id, content)
        .map_err(|error| Error::InvalidPage {
            page_number,
            reason: format!("could not append page number content: {error}"),
        })
}

fn validate_options(options: &PageNumberOptions) -> Result<()> {
    let char_count = options.template.chars().count();
    if char_count == 0 || char_count > MAX_TEMPLATE_CHARS {
        return Err(Error::InvalidPageNumbers {
            reason: format!("template must contain between 1 and {MAX_TEMPLATE_CHARS} characters"),
        });
    }
    let preview = options
        .template
        .replace("{page}", "1")
        .replace("{total}", "1");
    if !is_printable_ascii(&preview) {
        validate_unicode_text(&preview).map_err(|error| Error::InvalidPageNumbers {
            reason: error.to_string(),
        })?;
    }
    if !options.font_size.is_finite() || !(4.0..=144.0).contains(&options.font_size) {
        return Err(Error::InvalidPageNumbers {
            reason: "font_size must be between 4 and 144 points".to_owned(),
        });
    }
    if !options.margin_pt.is_finite() || !(0.0..=300.0).contains(&options.margin_pt) {
        return Err(Error::InvalidPageNumbers {
            reason: "margin_pt must be between 0 and 300 points".to_owned(),
        });
    }
    if !(options.opacity.is_finite() && 0.0 < options.opacity && options.opacity <= 1.0) {
        return Err(Error::InvalidPageNumbers {
            reason: "opacity must be greater than 0 and at most 1".to_owned(),
        });
    }
    Ok(())
}

fn placement_coordinates(
    visible_box: crate::PdfRect,
    text_width: f32,
    options: &PageNumberOptions,
) -> (f32, f32) {
    let x = match options.position {
        PageNumberPosition::BottomLeft | PageNumberPosition::TopLeft => {
            visible_box.left + options.margin_pt
        }
        PageNumberPosition::BottomCenter | PageNumberPosition::TopCenter => {
            let center = (visible_box.left + visible_box.right) * 0.5;
            (center - text_width * 0.5).max(visible_box.left + 4.0)
        }
        PageNumberPosition::BottomRight | PageNumberPosition::TopRight => {
            (visible_box.right - options.margin_pt - text_width).max(visible_box.left + 4.0)
        }
    };
    let y = match options.position {
        PageNumberPosition::BottomLeft
        | PageNumberPosition::BottomCenter
        | PageNumberPosition::BottomRight => visible_box.bottom + options.margin_pt,
        PageNumberPosition::TopLeft
        | PageNumberPosition::TopCenter
        | PageNumberPosition::TopRight => {
            (visible_box.top - options.margin_pt - options.font_size).max(visible_box.bottom + 4.0)
        }
    };
    (x, y)
}

#[allow(clippy::cast_precision_loss)]
fn estimate_helvetica_width(text: &str, font_size: f32) -> f32 {
    let units: f32 = text
        .chars()
        .map(|character| match character {
            ' ' | 'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!' | '|' => 0.28,
            'f' | 'j' | 'r' | 't' | '/' | '-' | '(' | ')' => 0.34,
            'm' | 'w' | 'M' | 'W' => 0.82,
            _ => 0.56,
        })
        .sum();
    units * font_size
}
