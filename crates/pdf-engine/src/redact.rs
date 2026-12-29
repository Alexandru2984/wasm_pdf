use std::collections::BTreeMap;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use serde::{Deserialize, Serialize};

use crate::page_tree::materialize_page_attributes;
use crate::watermark::resolved_dictionary;
use crate::{Error, PdfRect, Result, load_document, save_document, validate_input_size};

const MAX_REDACTION_REGIONS: usize = 1_000;
const MAX_STATE_DEPTH: usize = 64;
const MAX_FORM_DEPTH: usize = 8;

/// Rectangular area on a one-based page whose underlying content will be
/// physically stripped and covered by an opaque redaction box.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct RedactionRegion {
    pub page: u32,
    pub rectangle: PdfRect,
}

/// Permanently redact content intersecting the specified rectangles.
///
/// Unlike a visual-only overlay, this removes intersecting text operators
/// (`Tj`, `TJ`, `'`, `"` with per-segment `TJ` granularity), intersecting
/// `Image` `XObject` draws, intersecting content inside `Form` `XObject`s, and
/// intersecting page annotations (`/Annots`), then draws opaque black
/// redaction rectangles and prunes orphaned objects so stripped streams do not
/// linger in the output PDF.
///
/// Note: partial sub-region erasure inside a single raster image requires
/// rasterization; any raster image overlapping a redaction box is removed in
/// full rather than left hidden underneath the box.
///
/// # Errors
///
/// Returns an error for empty/invalid regions, out-of-bounds page numbers,
/// oversized input, malformed or encrypted PDF, or serialization failure.
pub fn redact(document: &[u8], regions: &[RedactionRegion]) -> Result<Vec<u8>> {
    validate_input_size([document])?;
    if regions.is_empty() {
        return Err(Error::InvalidRedaction {
            reason: "at least one redaction region is required".to_owned(),
        });
    }
    if regions.len() > MAX_REDACTION_REGIONS {
        return Err(Error::InvalidRedaction {
            reason: format!("at most {MAX_REDACTION_REGIONS} redaction regions are allowed"),
        });
    }

    let mut output = load_document(document, 0)?;
    let pages = output.get_pages();
    let page_count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let mut by_page = BTreeMap::<u32, Vec<PdfRect>>::new();

    for region in regions {
        if region.page == 0 || region.page > page_count {
            return Err(Error::InvalidPageRange {
                start: region.page,
                end: region.page,
                page_count,
            });
        }
        validate_rect(region.rectangle)?;
        by_page
            .entry(region.page)
            .or_default()
            .push(region.rectangle);
    }

    for (page_number, rects) in by_page {
        let page_id = pages
            .get(&page_number)
            .copied()
            .ok_or_else(|| Error::InvalidPage {
                page_number,
                reason: "page is missing from the page tree".to_owned(),
            })?;
        redact_page(&mut output, page_id, page_number, &rects)?;
    }

    output.prune_objects();
    output.renumber_objects();
    save_document(&mut output)
}

fn validate_rect(rect: PdfRect) -> Result<()> {
    if ![rect.left, rect.bottom, rect.right, rect.top]
        .iter()
        .all(|value| value.is_finite())
    {
        return Err(Error::InvalidRedaction {
            reason: "redaction rectangle coordinates must be finite".to_owned(),
        });
    }
    if rect.left >= rect.right || rect.bottom >= rect.top {
        return Err(Error::InvalidRedaction {
            reason: "redaction rectangle must have positive width and height".to_owned(),
        });
    }
    Ok(())
}

fn redact_page(
    document: &mut Document,
    page_id: ObjectId,
    page_number: u32,
    rects: &[PdfRect],
) -> Result<()> {
    let page = document
        .get_dictionary(page_id)
        .map_err(|error| Error::InvalidPage {
            page_number,
            reason: error.to_string(),
        })?;
    let mut page = materialize_page_attributes(document, page);

    // 1. Strip any annotations overlapping a redaction box.
    if let Ok(annots_obj) = page.get(b"Annots").cloned()
        && let Ok((_, Object::Array(items))) = document.dereference(&annots_obj)
    {
        let retained = items
            .iter()
            .filter(|item| !annotation_overlaps(document, item, rects))
            .cloned()
            .collect::<Vec<_>>();
        if retained.is_empty() {
            page.remove(b"Annots");
        } else {
            page.set("Annots", retained);
        }
    }

    // 2. Redact content stream and nested Form/Image XObjects.
    let raw_content = document.get_page_content(page_id);
    let mut resources = resolved_dictionary(document, page.get(b"Resources").ok());
    let redacted_ops = redact_operations(
        document,
        &mut resources,
        &raw_content,
        IDENTITY,
        rects,
        0,
        page_number,
    )?;

    // 3. Draw opaque black redaction bars on top of the cleared regions.
    let mut final_ops = redacted_ops;
    final_ops.push(Operation::new("q", vec![]));
    final_ops.push(Operation::new(
        "rg",
        vec![0.0_f32.into(), 0.0_f32.into(), 0.0_f32.into()],
    ));
    for rect in rects {
        final_ops.push(Operation::new(
            "re",
            vec![
                rect.left.into(),
                rect.bottom.into(),
                (rect.right - rect.left).into(),
                (rect.top - rect.bottom).into(),
            ],
        ));
        final_ops.push(Operation::new("f", vec![]));
    }
    final_ops.push(Operation::new("Q", vec![]));

    let encoded = Content {
        operations: final_ops,
    }
    .encode()
    .map_err(|error| Error::WriteFailed(format!("could not encode redacted page: {error}")))?;
    let mut stream = Stream::new(dictionary! {}, encoded);
    let _ = stream.compress();
    let new_content_id = document.add_object(stream);
    page.set("Resources", resources);
    page.set("Contents", new_content_id);
    document.objects.insert(page_id, Object::Dictionary(page));
    Ok(())
}

const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

#[derive(Clone, Copy)]
struct GraphicsState {
    ctm: [f32; 6],
    font_size: f32,
    char_spacing: f32,
    word_spacing: f32,
    horiz_scale: f32,
    leading: f32,
}

impl Default for GraphicsState {
    fn default() -> Self {
        Self {
            ctm: IDENTITY,
            font_size: 12.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            horiz_scale: 1.0,
            leading: 0.0,
        }
    }
}

fn redact_operations(
    document: &mut Document,
    resources: &mut Dictionary,
    raw_content: &[u8],
    base_ctm: [f32; 6],
    rects: &[PdfRect],
    depth: usize,
    page_number: u32,
) -> Result<Vec<Operation>> {
    let decoded = Content::decode(raw_content).map_err(|error| Error::InvalidPage {
        page_number,
        reason: format!("invalid PDF content stream: {error}"),
    })?;
    let mut out = Vec::with_capacity(decoded.operations.len());
    let mut stack = Vec::<GraphicsState>::new();
    let mut state = GraphicsState {
        ctm: base_ctm,
        ..GraphicsState::default()
    };
    let mut tm = IDENTITY;
    let mut tlm = IDENTITY;

    for operation in decoded.operations {
        match operation.operator.as_str() {
            "Tj" => {
                handle_single_text_op(&operation, &state, &mut tm, rects, &mut out);
            }
            "'" => {
                tlm = concat_matrix([1.0, 0.0, 0.0, 1.0, 0.0, -state.leading], tlm);
                tm = tlm;
                out.push(Operation::new("T*", vec![]));
                if let Some(text_obj) = operation.operands.first() {
                    let synthetic = Operation::new("Tj", vec![text_obj.clone()]);
                    handle_single_text_op(&synthetic, &state, &mut tm, rects, &mut out);
                }
            }
            "\"" => {
                if let Some(aw) = operand_f32(&operation.operands, 0) {
                    state.word_spacing = aw;
                    out.push(Operation::new("Tw", vec![aw.into()]));
                }
                if let Some(ac) = operand_f32(&operation.operands, 1) {
                    state.char_spacing = ac;
                    out.push(Operation::new("Tc", vec![ac.into()]));
                }
                tlm = concat_matrix([1.0, 0.0, 0.0, 1.0, 0.0, -state.leading], tlm);
                tm = tlm;
                out.push(Operation::new("T*", vec![]));
                if let Some(text_obj) = operation.operands.get(2) {
                    let synthetic = Operation::new("Tj", vec![text_obj.clone()]);
                    handle_single_text_op(&synthetic, &state, &mut tm, rects, &mut out);
                }
            }
            "TJ" => {
                handle_tj_array_op(&operation, &state, &mut tm, rects, &mut out);
            }
            "Do" => {
                if let Some(name) = operation
                    .operands
                    .first()
                    .and_then(|obj| obj.as_name().ok())
                {
                    if handle_xobject_do(
                        document,
                        resources,
                        name,
                        state.ctm,
                        rects,
                        depth,
                        page_number,
                    )? {
                        out.push(operation);
                    }
                } else {
                    out.push(operation);
                }
            }
            _ => {
                apply_state_operator(&operation, &mut stack, &mut state, &mut tm, &mut tlm);
                out.push(operation);
            }
        }
    }

    Ok(out)
}

fn apply_state_operator(
    operation: &Operation,
    stack: &mut Vec<GraphicsState>,
    state: &mut GraphicsState,
    tm: &mut [f32; 6],
    tlm: &mut [f32; 6],
) {
    match operation.operator.as_str() {
        "q" => {
            if stack.len() < MAX_STATE_DEPTH {
                stack.push(*state);
            }
        }
        "Q" => {
            if let Some(previous) = stack.pop() {
                *state = previous;
            }
        }
        "cm" => {
            if let Some(matrix) = operands_matrix(&operation.operands) {
                state.ctm = concat_matrix(matrix, state.ctm);
            }
        }
        "BT" => {
            *tm = IDENTITY;
            *tlm = IDENTITY;
        }
        "Tm" => {
            if let Some(matrix) = operands_matrix(&operation.operands) {
                *tm = matrix;
                *tlm = matrix;
            }
        }
        "Td" => {
            if let (Some(tx), Some(ty)) = (
                operand_f32(&operation.operands, 0),
                operand_f32(&operation.operands, 1),
            ) {
                *tlm = concat_matrix([1.0, 0.0, 0.0, 1.0, tx, ty], *tlm);
                *tm = *tlm;
            }
        }
        "TD" => {
            if let (Some(tx), Some(ty)) = (
                operand_f32(&operation.operands, 0),
                operand_f32(&operation.operands, 1),
            ) {
                state.leading = -ty;
                *tlm = concat_matrix([1.0, 0.0, 0.0, 1.0, tx, ty], *tlm);
                *tm = *tlm;
            }
        }
        "T*" => {
            *tlm = concat_matrix([1.0, 0.0, 0.0, 1.0, 0.0, -state.leading], *tlm);
            *tm = *tlm;
        }
        "TL" => {
            if let Some(leading) = operand_f32(&operation.operands, 0) {
                state.leading = leading;
            }
        }
        "Tc" => {
            if let Some(spacing) = operand_f32(&operation.operands, 0) {
                state.char_spacing = spacing;
            }
        }
        "Tw" => {
            if let Some(spacing) = operand_f32(&operation.operands, 0) {
                state.word_spacing = spacing;
            }
        }
        "Tz" => {
            if let Some(scale) = operand_f32(&operation.operands, 0) {
                state.horiz_scale = (scale / 100.0).max(0.01);
            }
        }
        "Tf" => {
            if let Some(size) = operand_f32(&operation.operands, 1) {
                state.font_size = size.abs().max(1.0);
            }
        }
        _ => {}
    }
}

fn handle_single_text_op(
    operation: &Operation,
    state: &GraphicsState,
    tm: &mut [f32; 6],
    rects: &[PdfRect],
    out: &mut Vec<Operation>,
) {
    let raw = operation
        .operands
        .first()
        .and_then(|obj| obj.as_str().ok())
        .unwrap_or_default();
    let width = estimate_text_advance(raw, state);
    let text_box = text_user_box(0.0, width, state, *tm);
    *tm = concat_matrix([1.0, 0.0, 0.0, 1.0, width, 0.0], *tm);
    if rects.iter().any(|rect| rects_intersect(text_box, *rect)) {
        out.push(Operation::new("Td", vec![width.into(), 0.0_f32.into()]));
    } else {
        out.push(operation.clone());
    }
}

fn handle_tj_array_op(
    operation: &Operation,
    state: &GraphicsState,
    tm: &mut [f32; 6],
    rects: &[PdfRect],
    out: &mut Vec<Operation>,
) {
    let Some(items) = operation
        .operands
        .first()
        .and_then(|obj| obj.as_array().ok())
    else {
        out.push(operation.clone());
        return;
    };

    let mut filtered = Vec::with_capacity(items.len());
    let mut cursor = 0.0_f32;
    let mut kept_any_string = false;

    for item in items {
        if let Ok(raw) = item.as_str() {
            let width = estimate_text_advance(raw, state);
            let seg_box = text_user_box(cursor, width, state, *tm);
            if rects.iter().any(|rect| rects_intersect(seg_box, *rect)) {
                let denom = (state.font_size * state.horiz_scale).max(0.01);
                let tj_adjust = -(width / denom) * 1000.0;
                filtered.push(Object::Real(tj_adjust));
            } else {
                kept_any_string = true;
                filtered.push(item.clone());
            }
            cursor += width;
        } else if let Ok(adjust) = item.as_float() {
            let delta = -(adjust / 1000.0) * state.font_size * state.horiz_scale;
            cursor += delta;
            filtered.push(item.clone());
        }
    }

    *tm = concat_matrix([1.0, 0.0, 0.0, 1.0, cursor, 0.0], *tm);
    if kept_any_string {
        out.push(Operation::new("TJ", vec![Object::Array(filtered)]));
    } else {
        out.push(Operation::new("Td", vec![cursor.into(), 0.0_f32.into()]));
    }
}

/// Returns `true` if the `Do` operator should be kept, `false` if stripped.
fn handle_xobject_do(
    document: &mut Document,
    resources: &mut Dictionary,
    name: &[u8],
    ctm: [f32; 6],
    rects: &[PdfRect],
    depth: usize,
    page_number: u32,
) -> Result<bool> {
    let mut xobjects = resolved_dictionary(document, resources.get(b"XObject").ok());
    let Ok(xobj_ref) = xobjects.get(name).cloned() else {
        return Ok(true);
    };
    let Ok((_, Object::Stream(stream))) = document.dereference(&xobj_ref) else {
        return Ok(true);
    };
    let subtype = stream
        .dict
        .get(b"Subtype")
        .and_then(Object::as_name)
        .unwrap_or_default();

    if subtype == b"Image" {
        let image_box = transform_rect(
            PdfRect {
                left: 0.0,
                bottom: 0.0,
                right: 1.0,
                top: 1.0,
            },
            ctm,
        );
        return Ok(!rects.iter().any(|rect| rects_intersect(image_box, *rect)));
    }

    if subtype == b"Form" && depth < MAX_FORM_DEPTH {
        let stream_clone = stream.clone();
        let form_matrix = stream_clone
            .dict
            .get(b"Matrix")
            .ok()
            .and_then(|value| document.dereference(value).ok())
            .and_then(|(_, obj)| obj.as_array().ok())
            .and_then(|arr| operands_matrix(arr))
            .unwrap_or(IDENTITY);
        let form_ctm = concat_matrix(form_matrix, ctm);
        let Ok(form_content) = stream_clone.decompressed_content() else {
            return Ok(true);
        };
        let mut form_resources =
            resolved_dictionary(document, stream_clone.dict.get(b"Resources").ok());
        let redacted_ops = redact_operations(
            document,
            &mut form_resources,
            &form_content,
            form_ctm,
            rects,
            depth + 1,
            page_number,
        )?;
        let encoded = Content {
            operations: redacted_ops,
        }
        .encode()
        .map_err(|error| Error::WriteFailed(format!("could not encode redacted Form: {error}")))?;
        let mut new_dict = stream_clone.dict;
        new_dict.remove(b"Filter");
        new_dict.remove(b"DecodeParms");
        new_dict.set("Resources", form_resources);
        let mut new_stream = Stream::new(new_dict, encoded);
        let _ = new_stream.compress();
        let new_id = document.add_object(new_stream);
        xobjects.set(name, new_id);
        resources.set("XObject", xobjects);
    }

    Ok(true)
}

fn annotation_overlaps(document: &Document, item: &Object, rects: &[PdfRect]) -> bool {
    let Ok((_, Object::Dictionary(dict))) = document.dereference(item) else {
        return false;
    };
    let Ok(rect_obj) = dict.get(b"Rect") else {
        return false;
    };
    let Ok((_, Object::Array(values))) = document.dereference(rect_obj) else {
        return false;
    };
    let [x1, y1, x2, y2] = values.as_slice() else {
        return false;
    };
    let read = |obj: &Object| {
        document
            .dereference(obj)
            .ok()
            .and_then(|(_, resolved)| resolved.as_float().ok())
    };
    let (Some(x1), Some(y1), Some(x2), Some(y2)) = (read(x1), read(y1), read(x2), read(y2)) else {
        return false;
    };
    let annot_rect = PdfRect {
        left: x1.min(x2),
        bottom: y1.min(y2),
        right: x1.max(x2),
        top: y1.max(y2),
    };
    rects.iter().any(|rect| rects_intersect(annot_rect, *rect))
}

#[allow(clippy::cast_precision_loss)]
fn estimate_text_advance(raw: &[u8], state: &GraphicsState) -> f32 {
    let glyph_count = raw.len().max(1) as f32;
    let mut space_count = 0_u32;
    for &byte in raw {
        if byte == b' ' {
            space_count = space_count.saturating_add(1);
        }
    }
    let base = glyph_count * (0.58 * state.font_size + state.char_spacing);
    (base + space_count as f32 * state.word_spacing).max(state.font_size * 0.4) * state.horiz_scale
}

fn text_user_box(x_start: f32, width: f32, state: &GraphicsState, tm: [f32; 6]) -> PdfRect {
    let local = PdfRect {
        left: x_start,
        bottom: -0.35 * state.font_size,
        right: x_start + width,
        top: 1.05 * state.font_size,
    };
    transform_rect(local, concat_matrix(tm, state.ctm))
}

fn transform_rect(rect: PdfRect, matrix: [f32; 6]) -> PdfRect {
    let [scale_x, skew_y, skew_x, scale_y, shift_x, shift_y] = matrix;
    let corners = [
        (rect.left, rect.bottom),
        (rect.right, rect.bottom),
        (rect.left, rect.top),
        (rect.right, rect.top),
    ];
    let mut left = f32::INFINITY;
    let mut bottom = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut top = f32::NEG_INFINITY;
    for (x, y) in corners {
        let tx = scale_x * x + skew_x * y + shift_x;
        let ty = skew_y * x + scale_y * y + shift_y;
        left = left.min(tx);
        bottom = bottom.min(ty);
        right = right.max(tx);
        top = top.max(ty);
    }
    PdfRect {
        left,
        bottom,
        right,
        top,
    }
}

fn rects_intersect(first: PdfRect, second: PdfRect) -> bool {
    first.left < second.right
        && first.right > second.left
        && first.bottom < second.top
        && first.top > second.bottom
}

fn concat_matrix(first: [f32; 6], second: [f32; 6]) -> [f32; 6] {
    let [a1, b1, c1, d1, e1, f1] = first;
    let [a2, b2, c2, d2, e2, f2] = second;
    [
        a1 * a2 + b1 * c2,
        a1 * b2 + b1 * d2,
        c1 * a2 + d1 * c2,
        c1 * b2 + d1 * d2,
        e1 * a2 + f1 * c2 + e2,
        e1 * b2 + f1 * d2 + f2,
    ]
}

fn operand_f32(operands: &[Object], index: usize) -> Option<f32> {
    let value = operands.get(index)?.as_float().ok()?;
    value.is_finite().then_some(value)
}

fn operands_matrix(operands: &[Object]) -> Option<[f32; 6]> {
    Some([
        operand_f32(operands, 0)?,
        operand_f32(operands, 1)?,
        operand_f32(operands, 2)?,
        operand_f32(operands, 3)?,
        operand_f32(operands, 4)?,
        operand_f32(operands, 5)?,
    ])
}
