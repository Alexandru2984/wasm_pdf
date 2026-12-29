use std::collections::BTreeMap;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use serde::{Deserialize, Serialize};

use crate::page_tree::materialize_page_attributes;
use crate::ttf_subset::{EmbeddedUnicodeFont, embed_subset_font, validate_unicode_text};
use crate::watermark::{is_printable_ascii, resolved_dictionary, unique_name};
use crate::{Error, PdfRect, Result, load_document, save_document, validate_input_size};

/// Maximum number of vector annotations applied in one operation.
pub const MAX_ANNOTATIONS: usize = 256;
const MAX_TEXT_CHARS: usize = 512;
const MAX_FREEHAND_POINTS: usize = 2048;

/// Single vector annotation painted permanently onto a PDF page content stream.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnnotationItem {
    /// Text box rendered in Helvetica (pure ASCII) or embedded Unicode subset font.
    Text {
        page: u32,
        x: f32,
        y: f32,
        text: String,
        font_size: f32,
        color: [f32; 3],
        opacity: f32,
    },
    /// Translucent highlight bar using `/BM /Multiply` so underlying text remains crisp.
    Highlight {
        page: u32,
        rectangle: PdfRect,
        color: [f32; 3],
        opacity: f32,
    },
    /// Stroked (and optionally filled) vector rectangle.
    Rectangle {
        page: u32,
        rectangle: PdfRect,
        stroke_color: [f32; 3],
        #[serde(default)]
        fill_color: Option<[f32; 3]>,
        line_width: f32,
        opacity: f32,
    },
    /// Freehand vector polyline (e.g. handwritten signature or markup stroke).
    Freehand {
        page: u32,
        points: Vec<[f32; 2]>,
        stroke_color: [f32; 3],
        line_width: f32,
        opacity: f32,
    },
}

impl AnnotationItem {
    const fn page(&self) -> u32 {
        match self {
            Self::Text { page, .. }
            | Self::Highlight { page, .. }
            | Self::Rectangle { page, .. }
            | Self::Freehand { page, .. } => *page,
        }
    }
}

/// Apply one or more vector annotations (text, highlights, rectangles, freehand
/// strokes) onto the specified PDF pages.
///
/// # Errors
///
/// Returns an error for empty/oversized annotation lists, invalid coordinates,
/// colors, opacity, out-of-range page numbers, unsupported Unicode codepoints,
/// or malformed/encrypted PDF input.
pub fn annotate(document: &[u8], annotations: &[AnnotationItem]) -> Result<Vec<u8>> {
    validate_input_size([document])?;
    if annotations.is_empty() {
        return Err(Error::InvalidAnnotation {
            reason: "at least one annotation is required".to_owned(),
        });
    }
    if annotations.len() > MAX_ANNOTATIONS {
        return Err(Error::InvalidAnnotation {
            reason: format!("at most {MAX_ANNOTATIONS} annotations are allowed per operation"),
        });
    }

    let mut output = load_document(document, 0)?;
    let pages = output.get_pages();
    let page_count = u32::try_from(pages.len()).unwrap_or(u32::MAX);

    let mut unicode_texts = Vec::new();
    let mut needs_ascii_font = false;
    for item in annotations {
        validate_item(item, page_count)?;
        if let AnnotationItem::Text { text, .. } = item {
            if is_printable_ascii(text) {
                needs_ascii_font = true;
            } else {
                validate_unicode_text(text).map_err(|error| Error::InvalidAnnotation {
                    reason: error.to_string(),
                })?;
                unicode_texts.push(text.as_str());
            }
        }
    }

    let ascii_font_id = needs_ascii_font.then(|| {
        output.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        })
    });
    let unicode_font = if unicode_texts.is_empty() {
        None
    } else {
        Some(embed_subset_font(&mut output, unicode_texts)?)
    };

    let mut grouped: BTreeMap<u32, Vec<&AnnotationItem>> = BTreeMap::new();
    for item in annotations {
        grouped.entry(item.page()).or_default().push(item);
    }

    for (page_number, items) in grouped {
        let Some(&page_id) = pages.get(&page_number) else {
            return Err(Error::InvalidPageRange {
                start: page_number,
                end: page_number,
                page_count,
            });
        };
        apply_page_annotations(
            &mut output,
            page_id,
            page_number,
            &items,
            ascii_font_id,
            unicode_font.as_ref(),
        )?;
    }

    save_document(&mut output)
}

fn validate_item(item: &AnnotationItem, page_count: u32) -> Result<()> {
    let page = item.page();
    if page == 0 || page > page_count {
        return Err(Error::InvalidPageRange {
            start: page,
            end: page,
            page_count,
        });
    }
    match item {
        AnnotationItem::Text {
            x,
            y,
            text,
            font_size,
            color,
            opacity,
            ..
        } => {
            if !x.is_finite() || !y.is_finite() {
                return Err(Error::InvalidAnnotation {
                    reason: "text coordinates must be finite".to_owned(),
                });
            }
            let len = text.chars().count();
            if len == 0 || len > MAX_TEXT_CHARS {
                return Err(Error::InvalidAnnotation {
                    reason: format!("text must be 1 to {MAX_TEXT_CHARS} characters"),
                });
            }
            if text.chars().any(char::is_control) {
                return Err(Error::InvalidAnnotation {
                    reason: "text must not contain control characters".to_owned(),
                });
            }
            if !font_size.is_finite() || !(4.0..=240.0).contains(font_size) {
                return Err(Error::InvalidAnnotation {
                    reason: "font_size must be between 4 and 240 pt".to_owned(),
                });
            }
            validate_color(*color)?;
            validate_opacity(*opacity)
        }
        AnnotationItem::Highlight {
            rectangle,
            color,
            opacity,
            ..
        } => {
            validate_rect(*rectangle)?;
            validate_color(*color)?;
            validate_opacity(*opacity)
        }
        AnnotationItem::Rectangle {
            rectangle,
            stroke_color,
            fill_color,
            line_width,
            opacity,
            ..
        } => {
            validate_rect(*rectangle)?;
            validate_color(*stroke_color)?;
            if let Some(fill) = fill_color {
                validate_color(*fill)?;
            }
            validate_line_width(*line_width)?;
            validate_opacity(*opacity)
        }
        AnnotationItem::Freehand {
            points,
            stroke_color,
            line_width,
            opacity,
            ..
        } => {
            if points.len() < 2 || points.len() > MAX_FREEHAND_POINTS {
                return Err(Error::InvalidAnnotation {
                    reason: format!(
                        "freehand stroke must have between 2 and {MAX_FREEHAND_POINTS} points"
                    ),
                });
            }
            if !points
                .iter()
                .all(|pt| pt[0].is_finite() && pt[1].is_finite())
            {
                return Err(Error::InvalidAnnotation {
                    reason: "freehand points must be finite numbers".to_owned(),
                });
            }
            validate_color(*stroke_color)?;
            validate_line_width(*line_width)?;
            validate_opacity(*opacity)
        }
    }
}

fn validate_rect(rect: PdfRect) -> Result<()> {
    if !rect.left.is_finite()
        || !rect.bottom.is_finite()
        || !rect.right.is_finite()
        || !rect.top.is_finite()
        || rect.left >= rect.right
        || rect.bottom >= rect.top
    {
        return Err(Error::InvalidAnnotation {
            reason: "annotation rectangle must have finite positive width and height".to_owned(),
        });
    }
    Ok(())
}

fn validate_color(rgb: [f32; 3]) -> Result<()> {
    if !rgb.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)) {
        return Err(Error::InvalidAnnotation {
            reason: "RGB color components must be between 0.0 and 1.0".to_owned(),
        });
    }
    Ok(())
}

fn validate_opacity(opacity: f32) -> Result<()> {
    if !(opacity.is_finite() && opacity > 0.0 && opacity <= 1.0) {
        return Err(Error::InvalidAnnotation {
            reason: "opacity must be in (0.0, 1.0]".to_owned(),
        });
    }
    Ok(())
}

fn validate_line_width(width: f32) -> Result<()> {
    if !width.is_finite() || !(0.25..=48.0).contains(&width) {
        return Err(Error::InvalidAnnotation {
            reason: "line_width must be between 0.25 and 48 pt".to_owned(),
        });
    }
    Ok(())
}

fn apply_page_annotations(
    doc: &mut Document,
    page_id: ObjectId,
    page_number: u32,
    items: &[&AnnotationItem],
    ascii_font_id: Option<ObjectId>,
    unicode_font: Option<&EmbeddedUnicodeFont>,
) -> Result<()> {
    let page = doc
        .get_dictionary(page_id)
        .map_err(|error| Error::InvalidPage {
            page_number,
            reason: error.to_string(),
        })?;
    let mut page = materialize_page_attributes(doc, page);
    let mut resources = resolved_dictionary(doc, page.get(b"Resources").ok());
    let mut fonts = resolved_dictionary(doc, resources.get(b"Font").ok());
    let mut states = resolved_dictionary(doc, resources.get(b"ExtGState").ok());

    let ascii_name = ascii_font_id.map(|id| {
        let name = unique_name(&fonts, "PdfEdAnnAsc");
        fonts.set(name.as_bytes(), id);
        name
    });
    let unicode_name = unicode_font.map(|font| {
        let name = unique_name(&fonts, "PdfEdAnnUni");
        fonts.set(name.as_bytes(), font.font_id);
        name
    });

    let mut ops = Vec::new();
    let mut state_cache: BTreeMap<(bool, u32), String> = BTreeMap::new();

    for item in items {
        let (is_multiply, opacity) = match item {
            AnnotationItem::Highlight { opacity, .. } => (true, *opacity),
            AnnotationItem::Text { opacity, .. }
            | AnnotationItem::Rectangle { opacity, .. }
            | AnnotationItem::Freehand { opacity, .. } => (false, *opacity),
        };
        let gs_name = get_or_add_gs(doc, &mut states, &mut state_cache, is_multiply, opacity);
        append_item_ops(
            &mut ops,
            item,
            &gs_name,
            ascii_name.as_deref(),
            unicode_name.as_deref(),
            unicode_font,
        );
    }

    resources.set("Font", fonts);
    resources.set("ExtGState", states);
    page.set("Resources", resources);

    let encoded = Content { operations: ops }
        .encode()
        .map_err(|error| Error::WriteFailed(error.to_string()))?;
    let stream_id = doc.add_object(Stream::new(Dictionary::new(), encoded));
    append_page_content(doc, &mut page, stream_id);
    doc.objects.insert(page_id, Object::Dictionary(page));
    Ok(())
}

fn get_or_add_gs(
    doc: &mut Document,
    states: &mut Dictionary,
    cache: &mut BTreeMap<(bool, u32), String>,
    is_multiply: bool,
    opacity: f32,
) -> String {
    let key = (is_multiply, opacity.to_bits());
    if let Some(existing) = cache.get(&key) {
        return existing.clone();
    }
    let bm = if is_multiply { "Multiply" } else { "Normal" };
    let gs_id = doc.add_object(dictionary! {
        "Type" => "ExtGState",
        "ca" => opacity,
        "CA" => opacity,
        "BM" => bm,
    });
    let name = unique_name(states, "PdfEdAnnGS");
    states.set(name.as_bytes(), gs_id);
    cache.insert(key, name.clone());
    name
}

fn append_item_ops(
    ops: &mut Vec<Operation>,
    item: &AnnotationItem,
    gs_name: &str,
    ascii_font_name: Option<&str>,
    unicode_font_name: Option<&str>,
    unicode_font: Option<&EmbeddedUnicodeFont>,
) {
    ops.push(Operation::new("q", vec![]));
    ops.push(Operation::new(
        "gs",
        vec![Object::Name(gs_name.as_bytes().to_vec())],
    ));
    match item {
        AnnotationItem::Text {
            x,
            y,
            text,
            font_size,
            color,
            ..
        } => {
            ops.push(Operation::new(
                "rg",
                vec![color[0].into(), color[1].into(), color[2].into()],
            ));
            let (font_key, text_obj) = if is_printable_ascii(text) {
                (
                    ascii_font_name.unwrap_or("F1"),
                    Object::string_literal(text.as_bytes()),
                )
            } else if let (Some(name), Some(font)) = (unicode_font_name, unicode_font) {
                (name, font.encode_text(text))
            } else {
                ("F1", Object::string_literal(text.as_bytes()))
            };
            ops.push(Operation::new("BT", vec![]));
            ops.push(Operation::new(
                "Tf",
                vec![
                    Object::Name(font_key.as_bytes().to_vec()),
                    (*font_size).into(),
                ],
            ));
            ops.push(Operation::new("Td", vec![(*x).into(), (*y).into()]));
            ops.push(Operation::new("Tj", vec![text_obj]));
            ops.push(Operation::new("ET", vec![]));
        }
        AnnotationItem::Highlight {
            rectangle, color, ..
        } => {
            let w = rectangle.right - rectangle.left;
            let h = rectangle.top - rectangle.bottom;
            ops.push(Operation::new(
                "rg",
                vec![color[0].into(), color[1].into(), color[2].into()],
            ));
            ops.push(Operation::new(
                "re",
                vec![
                    rectangle.left.into(),
                    rectangle.bottom.into(),
                    w.into(),
                    h.into(),
                ],
            ));
            ops.push(Operation::new("f", vec![]));
        }
        AnnotationItem::Rectangle {
            rectangle,
            stroke_color,
            fill_color,
            line_width,
            ..
        } => append_rectangle_ops(ops, *rectangle, *stroke_color, *fill_color, *line_width),
        AnnotationItem::Freehand {
            points,
            stroke_color,
            line_width,
            ..
        } => append_freehand_ops(ops, points, *stroke_color, *line_width),
    }
    ops.push(Operation::new("Q", vec![]));
}

fn append_rectangle_ops(
    ops: &mut Vec<Operation>,
    rectangle: PdfRect,
    stroke_color: [f32; 3],
    fill_color: Option<[f32; 3]>,
    line_width: f32,
) {
    let w = rectangle.right - rectangle.left;
    let h = rectangle.top - rectangle.bottom;
    ops.push(Operation::new("w", vec![line_width.into()]));
    ops.push(Operation::new(
        "RG",
        vec![
            stroke_color[0].into(),
            stroke_color[1].into(),
            stroke_color[2].into(),
        ],
    ));
    if let Some(fill) = fill_color {
        ops.push(Operation::new(
            "rg",
            vec![fill[0].into(), fill[1].into(), fill[2].into()],
        ));
    }
    ops.push(Operation::new(
        "re",
        vec![
            rectangle.left.into(),
            rectangle.bottom.into(),
            w.into(),
            h.into(),
        ],
    ));
    ops.push(Operation::new(
        if fill_color.is_some() { "B" } else { "S" },
        vec![],
    ));
}

fn append_freehand_ops(
    ops: &mut Vec<Operation>,
    points: &[[f32; 2]],
    stroke_color: [f32; 3],
    line_width: f32,
) {
    ops.push(Operation::new("w", vec![line_width.into()]));
    ops.push(Operation::new("J", vec![1_i64.into()]));
    ops.push(Operation::new("j", vec![1_i64.into()]));
    ops.push(Operation::new(
        "RG",
        vec![
            stroke_color[0].into(),
            stroke_color[1].into(),
            stroke_color[2].into(),
        ],
    ));
    ops.push(Operation::new(
        "m",
        vec![points[0][0].into(), points[0][1].into()],
    ));
    for point in &points[1..] {
        ops.push(Operation::new("l", vec![point[0].into(), point[1].into()]));
    }
    ops.push(Operation::new("S", vec![]));
}

fn append_page_content(doc: &Document, page: &mut Dictionary, new_stream_id: ObjectId) {
    let existing = page.get(b"Contents").ok().cloned();
    let next = match existing {
        Some(Object::Reference(id)) => {
            if let Ok(Object::Array(mut items)) = doc.get_object(id).cloned() {
                items.push(Object::Reference(new_stream_id));
                Object::Array(items)
            } else {
                Object::Array(vec![
                    Object::Reference(id),
                    Object::Reference(new_stream_id),
                ])
            }
        }
        Some(Object::Array(mut items)) => {
            items.push(Object::Reference(new_stream_id));
            Object::Array(items)
        }
        _ => Object::Reference(new_stream_id),
    };
    page.set("Contents", next);
}
