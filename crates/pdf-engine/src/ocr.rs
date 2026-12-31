use std::fmt::Write as _;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use serde::{Deserialize, Serialize};

use crate::crop::object_rectangle;
use crate::page_tree::{materialize_page_attributes, selected_pages};
use crate::ttf_subset::{EmbeddedUnicodeFont, embed_subset_font, supported_unicode_characters};
use crate::watermark::{resolved_dictionary, unique_name};
use crate::{
    Error, PageRange, RenderOptions, RenderedPage, Result, load_document, render_pages,
    save_document, validate_input_size,
};

pub const MAX_OCR_PAGES: usize = 12;
const MAX_OCR_EDGE: u32 = 2400;
const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
const MAX_LINES: usize = 20_000;
const MAX_LINE_CHARS: usize = 2048;
const MAX_PAGE_CONTENT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrLanguage {
    Eng,
    #[default]
    Ron,
    RonEng,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct OcrOptions {
    pub language: OcrLanguage,
    pub dpi: f32,
    pub searchable_pdf: bool,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            language: OcrLanguage::Ron,
            dpi: 200.0,
            searchable_pdf: true,
        }
    }
}

/// A recognized line and its bounding rectangle in the raster's top-left-origin pixels.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OcrLine {
    pub text: String,
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OcrPage {
    pub page_number: u32,
    pub width: u32,
    pub height: u32,
    pub confidence: f32,
    pub text: String,
    pub lines: Vec<OcrLine>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrLayerStatus {
    Added,
    TextOnly,
    ExistingText,
    UnreadableText,
    Empty,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OcrPageSummary {
    pub page_number: u32,
    pub confidence: f32,
    pub recognized_lines: usize,
    pub layer: OcrLayerStatus,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OcrReport {
    pub pages: Vec<OcrPageSummary>,
    pub replaced_characters: usize,
}

#[derive(Debug)]
pub struct OcrResult {
    pub text: String,
    pub pdf: Option<Vec<u8>>,
    pub report: OcrReport,
}

/// Rasterize the selected pages for a local OCR recognizer, with a tighter
/// page and resolution budget than general-purpose image export.
///
/// # Errors
///
/// Returns an error for malformed or encrypted PDFs, out-of-range pages,
/// unsupported options, or rendering and memory limits.
pub fn prepare_ocr_pages(
    document: &[u8],
    ranges: &[PageRange],
    options: &OcrOptions,
) -> Result<Vec<RenderedPage>> {
    validate_input_size([document])?;
    validate_options(*options)?;
    let source = load_document(document, 0)?;
    let count = u32::try_from(source.get_pages().len()).unwrap_or(u32::MAX);
    let selected = selected_pages(ranges, count)?;
    check_page_limit(selected.len())?;
    drop(source);
    render_pages(
        document,
        ranges,
        &RenderOptions {
            dpi: options.dpi,
            max_dimension_px: Some(MAX_OCR_EDGE),
            transparent_background: false,
        },
    )
}

/// Assemble recognized text and optionally add an invisible Unicode text
/// layer to the original PDF. Pages containing extractable text are kept
/// intact to avoid duplicate searchable content.
///
/// # Errors
///
/// Returns an error for invalid OCR data, page geometry or references,
/// excessive input, malformed/encrypted PDF or serialization failure.
pub fn finish_ocr(
    document: &[u8],
    ranges: &[PageRange],
    options: &OcrOptions,
    mut recognized: Vec<OcrPage>,
) -> Result<OcrResult> {
    validate_input_size([document])?;
    validate_options(*options)?;
    let mut output = load_document(document, 0)?;
    let pages = output.get_pages();
    let count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let selected = selected_pages(ranges, count)?;
    check_page_limit(selected.len())?;
    validate_recognition(&recognized, &selected.into_iter().collect::<Vec<_>>())?;
    if options.language != OcrLanguage::Eng {
        for page in &mut recognized {
            page.text = normalize_romanian(&page.text);
            for line in &mut page.lines {
                line.text = normalize_romanian(&line.text);
            }
        }
    }

    let mut text = String::new();
    let mut report = OcrReport {
        pages: Vec::with_capacity(recognized.len()),
        replaced_characters: 0,
    };
    for page in &recognized {
        if !text.is_empty() {
            text.push('\n');
        }
        writeln!(text, "--- Page {} ---", page.page_number)
            .map_err(|error| invalid(error.to_string()))?;
        text.push_str(page.text.trim_end());
        text.push('\n');
        let layer = if !options.searchable_pdf {
            OcrLayerStatus::TextOnly
        } else if page.lines.is_empty() {
            OcrLayerStatus::Empty
        } else {
            match output.extract_text_with_limit(&[page.page_number], MAX_PAGE_CONTENT_BYTES) {
                Ok(existing) if existing.trim().is_empty() => OcrLayerStatus::Added,
                Ok(_) => OcrLayerStatus::ExistingText,
                Err(_) => OcrLayerStatus::UnreadableText,
            }
        };
        report.pages.push(OcrPageSummary {
            page_number: page.page_number,
            confidence: page.confidence,
            recognized_lines: page.lines.len(),
            layer,
        });
    }

    let mut pdf = None;
    if options.searchable_pdf {
        if report
            .pages
            .iter()
            .any(|page| page.layer == OcrLayerStatus::Added)
        {
            let eligible = recognized
                .iter_mut()
                .zip(&report.pages)
                .filter(|(_, summary)| summary.layer == OcrLayerStatus::Added)
                .flat_map(|(page, _)| &mut page.lines);
            let mut lines = eligible.collect::<Vec<_>>();
            let supported =
                supported_unicode_characters(lines.iter().map(|line| line.text.as_str()))?;
            for line in &mut lines {
                line.text = line
                    .text
                    .chars()
                    .map(|character| {
                        if supported.contains(&character) {
                            character
                        } else {
                            report.replaced_characters += 1;
                            '?'
                        }
                    })
                    .collect();
            }
            let font = embed_subset_font(&mut output, lines.iter().map(|line| line.text.as_str()))?;
            for (page, summary) in recognized.iter().zip(&report.pages) {
                if summary.layer == OcrLayerStatus::Added {
                    add_text_layer(&mut output, pages[&page.page_number], page, &font)?;
                }
            }
            pdf = Some(save_document(&mut output)?);
        } else {
            pdf = Some(document.to_vec());
        }
    }
    Ok(OcrResult { text, pdf, report })
}

// Romanian OCR models also contain the historical cedilla codepoints.
// Use the modern comma-below spelling without guessing missing accents.
fn normalize_romanian(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            'ş' => 'ș',
            'Ş' => 'Ș',
            'ţ' => 'ț',
            'Ţ' => 'Ț',
            other => other,
        })
        .collect()
}

fn validate_options(options: OcrOptions) -> Result<()> {
    if !(144.0..=240.0).contains(&options.dpi) {
        return Err(invalid("OCR DPI must be between 144 and 240"));
    }
    Ok(())
}

fn check_page_limit(count: usize) -> Result<()> {
    if count > MAX_OCR_PAGES {
        return Err(invalid(format!(
            "OCR supports at most {MAX_OCR_PAGES} pages per request"
        )));
    }
    Ok(())
}

fn validate_recognition(pages: &[OcrPage], selected: &[u32]) -> Result<()> {
    if pages.len() != selected.len()
        || pages
            .iter()
            .zip(selected)
            .any(|(page, number)| page.page_number != *number)
    {
        return Err(invalid(
            "recognition does not match the selected pages in order",
        ));
    }
    let mut text_bytes = 0_usize;
    let mut lines = 0_usize;
    for page in pages {
        if !(1..=MAX_OCR_EDGE).contains(&page.width)
            || !(1..=MAX_OCR_EDGE).contains(&page.height)
            || !(0.0..=100.0).contains(&page.confidence)
        {
            return Err(invalid("invalid OCR page dimensions or confidence"));
        }
        text_bytes = text_bytes.saturating_add(page.text.len());
        lines = lines.saturating_add(page.lines.len());
        for line in &page.lines {
            text_bytes = text_bytes.saturating_add(line.text.len());
            if line.text.trim().is_empty()
                || line.text.chars().count() > MAX_LINE_CHARS
                || line.text.chars().any(char::is_control)
                || line.x0 >= line.x1
                || line.y0 >= line.y1
                || line.x1 > page.width
                || line.y1 > page.height
            {
                return Err(invalid("invalid OCR line text or bounding box"));
            }
        }
        if text_bytes > MAX_TEXT_BYTES || lines > MAX_LINES {
            return Err(invalid("OCR text or line count exceeds the memory budget"));
        }
    }
    Ok(())
}

struct LayerGeometry {
    // Origin and unit vectors of the rotated visible page, in PDF user space.
    origin: [f32; 2],
    right: [f32; 2],
    up: [f32; 2],
    width: f32,
    height: f32,
}

fn layer_geometry(
    document: &Document,
    page: &Dictionary,
    page_number: u32,
) -> Result<LayerGeometry> {
    let media = object_rectangle(
        document,
        page.get(b"MediaBox")
            .map_err(|_| invalid("missing MediaBox"))?,
        page_number,
    )?;
    let crop = match page.get(b"CropBox") {
        Ok(value) => object_rectangle(document, value, page_number)?,
        Err(_) => media,
    };
    let left = media.left.max(crop.left);
    let bottom = media.bottom.max(crop.bottom);
    let right = media.right.min(crop.right);
    let top = media.top.min(crop.top);
    let width = right - left;
    let height = top - bottom;
    if !width.is_finite() || !height.is_finite() || width < 1.0 || height < 1.0 {
        return Err(invalid("invalid visible page box for OCR"));
    }
    let rotation = match page.get(b"Rotate") {
        Ok(value) => document
            .dereference(value)
            .and_then(|(_, value)| value.as_i64())
            .map_err(|_| invalid("invalid page rotation"))?
            .rem_euclid(360),
        Err(_) => 0,
    };
    let (origin, right_axis, up, width, height) = match rotation {
        0 => ([left, bottom], [1.0, 0.0], [0.0, 1.0], width, height),
        90 => ([right, bottom], [0.0, 1.0], [-1.0, 0.0], height, width),
        180 => ([right, top], [-1.0, 0.0], [0.0, -1.0], width, height),
        270 => ([left, top], [0.0, -1.0], [1.0, 0.0], height, width),
        _ => return Err(invalid("page rotation must be a multiple of 90 degrees")),
    };
    Ok(LayerGeometry {
        origin,
        right: right_axis,
        up,
        width,
        height,
    })
}

fn add_text_layer(
    document: &mut Document,
    page_id: ObjectId,
    recognized: &OcrPage,
    font: &EmbeddedUnicodeFont,
) -> Result<()> {
    let original = document
        .get_dictionary(page_id)
        .map_err(|error| invalid(error.to_string()))?;
    let mut page = materialize_page_attributes(document, original);
    let geometry = layer_geometry(document, &page, recognized.page_number)?;
    let mut resources = resolved_dictionary(document, page.get(b"Resources").ok());
    let mut fonts = resolved_dictionary(document, resources.get(b"Font").ok());
    let name = unique_name(&fonts, "PdfEditorOCR");
    fonts.set(name.as_bytes(), font.font_id);
    resources.set("Font", fonts);
    page.set("Resources", resources);

    let operations = text_operations(recognized, &geometry, font, &name)?;
    let content = Content { operations }
        .encode()
        .map_err(|error| invalid(error.to_string()))?;

    // Put the invisible layer before the existing streams to keep their
    // drawing state and original stream references intact.
    let mut contents = match page.get(b"Contents") {
        Ok(value) => match document
            .dereference(value)
            .map_err(|error| invalid(error.to_string()))?
            .1
        {
            Object::Array(items) => items.clone(),
            Object::Stream(_) if matches!(value, Object::Reference(_)) => vec![value.clone()],
            Object::Null => Vec::new(),
            _ => return Err(invalid("invalid page Contents for OCR")),
        },
        Err(_) => Vec::new(),
    };
    let layer = document.add_object(Stream::new(Dictionary::new(), content));
    contents.insert(0, Object::Reference(layer));
    page.set("Contents", contents);
    document.objects.insert(page_id, Object::Dictionary(page));
    Ok(())
}

#[allow(clippy::cast_precision_loss)]
fn text_operations(
    page: &OcrPage,
    geometry: &LayerGeometry,
    font: &EmbeddedUnicodeFont,
    name: &str,
) -> Result<Vec<Operation>> {
    let scale_x = geometry.width / page.width as f32;
    let scale_y = geometry.height / page.height as f32;
    let mut operations = vec![
        Operation::new("q", vec![]),
        Operation::new("BT", vec![]),
        Operation::new("Tr", vec![3.into()]),
    ];
    for line in &page.lines {
        let line_height = (line.y1 - line.y0) as f32 * scale_y;
        let width = (line.x1 - line.x0) as f32 * scale_x;
        let x = line.x0 as f32 * scale_x;
        let y = (page.height - line.y1) as f32 * scale_y + 0.2 * line_height;
        let font_size = line_height;
        let stretch = width / font.measure_width(&line.text, font_size);
        let x_position = geometry.origin[0] + geometry.right[0] * x + geometry.up[0] * y;
        let y_position = geometry.origin[1] + geometry.right[1] * x + geometry.up[1] * y;
        let matrix = [
            geometry.right[0] * stretch,
            geometry.right[1] * stretch,
            geometry.up[0],
            geometry.up[1],
            x_position,
            y_position,
        ];
        if !font_size.is_finite()
            || font_size <= 0.0
            || stretch <= 0.0
            || matrix.iter().any(|value| !value.is_finite())
        {
            return Err(invalid("OCR text transform is out of range"));
        }
        operations.extend([
            Operation::new(
                "Tf",
                vec![Object::Name(name.as_bytes().to_vec()), font_size.into()],
            ),
            Operation::new("Tm", matrix.into_iter().map(Object::from).collect()),
            Operation::new("Tj", vec![font.encode_text(&line.text)]),
        ]);
    }
    operations.extend([Operation::new("ET", vec![]), Operation::new("Q", vec![])]);
    Ok(operations)
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::OcrFailed {
        reason: reason.into(),
    }
}
