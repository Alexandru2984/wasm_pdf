use std::collections::{BTreeMap, BTreeSet};

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat, dictionary};
use serde::{Deserialize, Serialize};

use crate::crop::object_rectangle;
use crate::ttf_subset::{EmbeddedUnicodeFont, embed_subset_font, validate_unicode_text};
use crate::watermark::is_printable_ascii;
use crate::{Error, Result, flatten, load_document, save_document, validate_input_size};

const MAX_FORM_FIELDS: usize = 1024;
const MAX_FIELD_VALUE_CHARS: usize = 4096;
const MAX_FIELD_DEPTH: usize = 16;

/// Category of an interactive PDF `AcroForm` field.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FormFieldType {
    Text,
    Checkbox,
    Choice,
    Signature,
    Other,
}

/// Metadata and current value of a single `AcroForm` field.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FormFieldInfo {
    pub name: String,
    pub field_type: FormFieldType,
    pub value: String,
    pub tooltip: Option<String>,
    pub options: Vec<String>,
    pub page_number: Option<u32>,
    pub read_only: bool,
    pub multiline: bool,
}

/// Request options for [`fill_form`].
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct FormFillOptions {
    /// Map of full qualified field name to desired value.
    pub values: BTreeMap<String, String>,
    /// When `true`, flattens all form widgets into permanent page content after filling.
    #[serde(default)]
    pub flatten: bool,
}

#[derive(Clone)]
struct ResolvedField {
    info: FormFieldInfo,
    field_id: ObjectId,
    widget_ids: Vec<ObjectId>,
}

/// Inspect all interactive `AcroForm` fields in a PDF document.
///
/// # Errors
///
/// Returns an error for oversized, malformed, or encrypted PDF documents.
pub fn inspect_form_fields(document: &[u8]) -> Result<Vec<FormFieldInfo>> {
    validate_input_size([document])?;
    let doc = load_document(document, 0)?;
    let resolved = collect_form_fields(&doc);
    Ok(resolved.into_iter().map(|entry| entry.info).collect())
}

/// Fill `AcroForm` text, checkbox, and choice fields, regenerating crisp
/// appearance streams (with automatic Unicode font subsetting for non-ASCII
/// characters such as Romanian diacritics) and optionally flattening the form.
///
/// # Errors
///
/// Returns an error if the document has no fillable fields, if any requested
/// value contains unsupported control/codepoint characters, or if saving fails.
pub fn fill_form(document: &[u8], options: &FormFillOptions) -> Result<Vec<u8>> {
    validate_input_size([document])?;
    for (name, val) in &options.values {
        if val.chars().count() > MAX_FIELD_VALUE_CHARS {
            return Err(Error::FormError {
                reason: format!("field '{name}' value exceeds {MAX_FIELD_VALUE_CHARS} characters"),
            });
        }
        if val
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\r')
        {
            return Err(Error::FormError {
                reason: format!("field '{name}' contains unsupported control characters"),
            });
        }
    }

    let mut doc = load_document(document, 0)?;
    let resolved = collect_form_fields(&doc);
    if resolved.is_empty() {
        return Err(Error::FormError {
            reason: "document contains no interactive AcroForm fields".to_owned(),
        });
    }

    let (ascii_font_id, unicode_font) = prepare_form_fonts(&mut doc, &resolved, &options.values)?;

    let mut updated_count = 0_usize;
    for entry in &resolved {
        let Some(new_val) = options.values.get(&entry.info.name) else {
            continue;
        };
        if entry.info.read_only
            || matches!(
                entry.info.field_type,
                FormFieldType::Signature | FormFieldType::Other
            )
        {
            continue;
        }
        match entry.info.field_type {
            FormFieldType::Text | FormFieldType::Choice => {
                apply_text_field(
                    &mut doc,
                    entry,
                    new_val,
                    ascii_font_id,
                    unicode_font.as_ref(),
                )?;
                updated_count += 1;
            }
            FormFieldType::Checkbox => {
                let checked = parse_bool_value(new_val);
                apply_checkbox_field(&mut doc, entry, checked)?;
                updated_count += 1;
            }
            FormFieldType::Signature | FormFieldType::Other => {}
        }
    }

    if updated_count == 0 && !options.flatten {
        return Err(Error::FormError {
            reason: "none of the supplied field names matched writable form fields".to_owned(),
        });
    }

    clear_need_appearances(&mut doc);
    let saved = save_document(&mut doc)?;
    if options.flatten {
        flatten(&saved)
    } else {
        Ok(saved)
    }
}

fn prepare_form_fonts(
    doc: &mut Document,
    resolved: &[ResolvedField],
    values: &BTreeMap<String, String>,
) -> Result<(Option<ObjectId>, Option<EmbeddedUnicodeFont>)> {
    let mut unicode_texts = Vec::new();
    let mut needs_ascii_font = false;
    for entry in resolved {
        let Some(new_val) = values.get(&entry.info.name) else {
            continue;
        };
        if entry.info.read_only
            || !matches!(
                entry.info.field_type,
                FormFieldType::Text | FormFieldType::Choice
            )
        {
            continue;
        }
        let cleaned = new_val.replace('\r', "");
        if cleaned.is_empty() {
            continue;
        }
        if cleaned.lines().all(is_printable_ascii) {
            needs_ascii_font = true;
        } else {
            for line in cleaned.lines() {
                validate_unicode_text(line).map_err(|error| Error::FormError {
                    reason: error.to_string(),
                })?;
            }
            unicode_texts.push(cleaned);
        }
    }

    let ascii_font_id = needs_ascii_font.then(|| {
        doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        })
    });
    let unicode_font = if unicode_texts.is_empty() {
        None
    } else {
        let refs = unicode_texts
            .iter()
            .flat_map(|text| text.lines())
            .collect::<Vec<_>>();
        Some(embed_subset_font(doc, refs)?)
    };
    Ok((ascii_font_id, unicode_font))
}

fn collect_form_fields(doc: &Document) -> Vec<ResolvedField> {
    let page_by_annot = build_widget_page_map(doc);
    let mut results = Vec::new();
    let mut seen_names = BTreeSet::new();

    let Ok(catalog) = doc.catalog() else {
        return results;
    };
    let Ok(acro_obj) = catalog.get(b"AcroForm") else {
        return results;
    };
    let Ok((_, Object::Dictionary(acro))) = doc.dereference(acro_obj) else {
        return results;
    };
    let Ok(fields_obj) = acro.get(b"Fields") else {
        return results;
    };
    let Ok((_, Object::Array(fields))) = doc.dereference(fields_obj) else {
        return results;
    };

    for field_ref in fields {
        if results.len() >= MAX_FORM_FIELDS {
            break;
        }
        if let Ok(id) = field_ref.as_reference() {
            walk_field_tree(
                doc,
                id,
                "",
                None,
                0,
                &[],
                0,
                &page_by_annot,
                &mut seen_names,
                &mut results,
            );
        }
    }
    results
}

#[allow(clippy::too_many_arguments)]
fn walk_field_tree(
    doc: &Document,
    field_id: ObjectId,
    prefix: &str,
    inherited_type: Option<&[u8]>,
    inherited_flags: i64,
    inherited_opt: &[String],
    depth: usize,
    page_by_annot: &BTreeMap<ObjectId, u32>,
    seen_names: &mut BTreeSet<String>,
    results: &mut Vec<ResolvedField>,
) {
    if depth > MAX_FIELD_DEPTH || results.len() >= MAX_FORM_FIELDS {
        return;
    }
    let Ok(dict) = doc.get_dictionary(field_id) else {
        return;
    };
    let local_name = read_pdf_text(doc, dict, b"T");
    let full_name = match (&local_name, prefix.is_empty()) {
        (Some(name), true) => name.clone(),
        (Some(name), false) => format!("{prefix}.{name}"),
        (None, _) => prefix.to_owned(),
    };
    let ft = dict
        .get(b"FT")
        .and_then(Object::as_name)
        .ok()
        .or(inherited_type);
    let ff = dict
        .get(b"Ff")
        .and_then(Object::as_i64)
        .unwrap_or(inherited_flags);
    let local_opts = read_choice_options(doc, dict);
    let options = if local_opts.is_empty() {
        inherited_opt.to_vec()
    } else {
        local_opts
    };

    // Inspect /Kids: distinguish pure widget kids from child sub-fields (which have /T).
    let kids = dict
        .get(b"Kids")
        .ok()
        .and_then(|obj| doc.dereference(obj).ok())
        .and_then(|(_, obj)| obj.as_array().ok())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_reference().ok())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let has_named_child = kids.iter().any(|&kid_id| {
        doc.get_dictionary(kid_id)
            .ok()
            .and_then(|d| d.get(b"T").ok())
            .is_some()
    });
    if has_named_child {
        for kid_id in kids {
            walk_field_tree(
                doc,
                kid_id,
                &full_name,
                ft,
                ff,
                &options,
                depth + 1,
                page_by_annot,
                seen_names,
                results,
            );
        }
        return;
    }

    if full_name.is_empty() || !seen_names.insert(full_name.clone()) {
        return;
    }

    let field_type = classify_field_type(ft, ff);
    let widget_ids = if kids.is_empty() {
        vec![field_id]
    } else {
        kids
    };
    let page_number = widget_ids
        .iter()
        .find_map(|wid| page_by_annot.get(wid).copied());
    let value = read_field_value(doc, dict, &widget_ids, field_type);
    let tooltip = read_pdf_text(doc, dict, b"TU");

    results.push(ResolvedField {
        info: FormFieldInfo {
            name: full_name,
            field_type,
            value,
            tooltip,
            options,
            page_number,
            read_only: (ff & 1) != 0,
            multiline: (ff & (1 << 12)) != 0,
        },
        field_id,
        widget_ids,
    });
}

fn classify_field_type(ft: Option<&[u8]>, ff: i64) -> FormFieldType {
    match ft {
        Some(b"Tx") => FormFieldType::Text,
        Some(b"Ch") => FormFieldType::Choice,
        Some(b"Sig") => FormFieldType::Signature,
        Some(b"Btn") => {
            let is_pushbutton = (ff & (1 << 16)) != 0;
            let is_radio = (ff & (1 << 15)) != 0;
            if is_pushbutton || is_radio {
                FormFieldType::Other
            } else {
                FormFieldType::Checkbox
            }
        }
        _ => FormFieldType::Other,
    }
}

fn read_field_value(
    doc: &Document,
    field_dict: &Dictionary,
    widget_ids: &[ObjectId],
    field_type: FormFieldType,
) -> String {
    if field_type == FormFieldType::Checkbox {
        let state = field_dict
            .get(b"V")
            .and_then(Object::as_name)
            .ok()
            .or_else(|| {
                widget_ids.first().and_then(|wid| {
                    doc.get_dictionary(*wid)
                        .ok()
                        .and_then(|d| d.get(b"AS").and_then(Object::as_name).ok())
                })
            });
        return match state {
            Some(name) if name != b"Off" => "true".to_owned(),
            _ => "false".to_owned(),
        };
    }
    read_pdf_text(doc, field_dict, b"V").unwrap_or_default()
}

fn apply_text_field(
    doc: &mut Document,
    entry: &ResolvedField,
    new_val: &str,
    ascii_font_id: Option<ObjectId>,
    unicode_font: Option<&EmbeddedUnicodeFont>,
) -> Result<()> {
    let cleaned = new_val.replace('\r', "");
    let value_obj = pdf_string_object(&cleaned);
    if let Ok(dict) = doc.get_dictionary_mut(entry.field_id) {
        dict.set("V", value_obj.clone());
    }

    for &widget_id in &entry.widget_ids {
        let rect = widget_rect(doc, widget_id);
        let ap_id = build_text_appearance(
            doc,
            rect,
            &cleaned,
            entry.info.multiline,
            ascii_font_id,
            unicode_font,
        )?;
        if let Ok(widget) = doc.get_dictionary_mut(widget_id) {
            widget.set("V", value_obj.clone());
            widget.set("AP", dictionary! { "N" => ap_id });
        }
    }
    Ok(())
}

fn build_text_appearance(
    doc: &mut Document,
    (w, h): (f32, f32),
    text: &str,
    multiline: bool,
    ascii_font_id: Option<ObjectId>,
    unicode_font: Option<&EmbeddedUnicodeFont>,
) -> Result<ObjectId> {
    let mut resources = Dictionary::new();
    let mut ops = vec![
        Operation::new("Tx", vec![]), // placeholder replaced below
    ];
    ops.clear();
    ops.push(Operation::new("q", vec![]));
    ops.push(Operation::new(
        "rg",
        vec![0.1_f32.into(), 0.1_f32.into(), 0.1_f32.into()],
    ));

    if !text.is_empty() {
        let use_unicode = !text.lines().all(is_printable_ascii);
        let font_id = if use_unicode {
            unicode_font.map(|f| f.font_id)
        } else {
            ascii_font_id
        };
        if let Some(fid) = font_id {
            resources.set("Font", dictionary! { "F1" => fid });
            let lines: Vec<&str> = if multiline {
                text.lines().collect()
            } else {
                vec![text.lines().next().unwrap_or("")]
            };
            let font_size = if multiline {
                10.5_f32.min((h - 4.0).max(6.0))
            } else {
                (h * 0.62).clamp(7.0, 13.0)
            };
            let step = font_size * 1.25;
            let mut cursor_y = if multiline {
                (h - font_size - 3.0).max(2.0)
            } else {
                ((h - font_size) * 0.5 + font_size * 0.15).max(2.0)
            };

            for line in lines {
                if cursor_y < 1.0 {
                    break;
                }
                let text_obj = if use_unicode {
                    unicode_font.map_or_else(
                        || Object::string_literal(line),
                        |font| font.encode_text(line),
                    )
                } else {
                    Object::string_literal(line)
                };
                ops.push(Operation::new("BT", vec![]));
                ops.push(Operation::new("Tf", vec!["F1".into(), font_size.into()]));
                ops.push(Operation::new("Td", vec![3.0_f32.into(), cursor_y.into()]));
                ops.push(Operation::new("Tj", vec![text_obj]));
                ops.push(Operation::new("ET", vec![]));
                cursor_y -= step;
            }
        }
    }
    ops.push(Operation::new("Q", vec![]));

    let bytes = Content { operations: ops }
        .encode()
        .map_err(|error| Error::WriteFailed(error.to_string()))?;
    let stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.0_f32.into(), 0.0_f32.into(), w.into(), h.into()],
            "Resources" => resources,
        },
        bytes,
    );
    Ok(doc.add_object(Object::Stream(stream)))
}

fn apply_checkbox_field(doc: &mut Document, entry: &ResolvedField, checked: bool) -> Result<()> {
    let on_name = detect_checkbox_on_state(doc, &entry.widget_ids);
    let active_state = if checked {
        on_name.clone()
    } else {
        b"Off".to_vec()
    };

    if let Ok(dict) = doc.get_dictionary_mut(entry.field_id) {
        dict.set("V", Object::Name(active_state.clone()));
    }

    for &widget_id in &entry.widget_ids {
        let (w, h) = widget_rect(doc, widget_id);
        let on_stream_id = build_checkbox_appearance(doc, w, h, true)?;
        let off_stream_id = build_checkbox_appearance(doc, w, h, false)?;
        let mut ap_n = Dictionary::new();
        ap_n.set(on_name.clone(), on_stream_id);
        ap_n.set("Off", off_stream_id);
        if let Ok(widget) = doc.get_dictionary_mut(widget_id) {
            widget.set("V", Object::Name(active_state.clone()));
            widget.set("AS", Object::Name(active_state.clone()));
            widget.set("AP", dictionary! { "N" => ap_n });
        }
    }
    Ok(())
}

fn build_checkbox_appearance(
    doc: &mut Document,
    w: f32,
    h: f32,
    checked: bool,
) -> Result<ObjectId> {
    let mut ops = vec![
        Operation::new("q", vec![]),
        Operation::new(
            "RG",
            vec![0.15_f32.into(), 0.15_f32.into(), 0.15_f32.into()],
        ),
        Operation::new("w", vec![1.0_f32.into()]),
        Operation::new(
            "re",
            vec![
                0.5_f32.into(),
                0.5_f32.into(),
                (w - 1.0).max(1.0).into(),
                (h - 1.0).max(1.0).into(),
            ],
        ),
        Operation::new("S", vec![]),
    ];
    if checked {
        ops.push(Operation::new(
            "w",
            vec![(w.min(h) * 0.14).clamp(1.2, 3.0).into()],
        ));
        ops.push(Operation::new("J", vec![1_i64.into()]));
        ops.push(Operation::new("j", vec![1_i64.into()]));
        ops.push(Operation::new(
            "m",
            vec![(w * 0.2).into(), (h * 0.52).into()],
        ));
        ops.push(Operation::new(
            "l",
            vec![(w * 0.42).into(), (h * 0.25).into()],
        ));
        ops.push(Operation::new(
            "l",
            vec![(w * 0.82).into(), (h * 0.78).into()],
        ));
        ops.push(Operation::new("S", vec![]));
    }
    ops.push(Operation::new("Q", vec![]));

    let bytes = Content { operations: ops }
        .encode()
        .map_err(|error| Error::WriteFailed(error.to_string()))?;
    let stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.0_f32.into(), 0.0_f32.into(), w.into(), h.into()],
        },
        bytes,
    );
    Ok(doc.add_object(Object::Stream(stream)))
}

fn detect_checkbox_on_state(doc: &Document, widget_ids: &[ObjectId]) -> Vec<u8> {
    for &wid in widget_ids {
        if let Ok(widget) = doc.get_dictionary(wid)
            && let Ok(ap) = widget.get(b"AP")
            && let Ok((_, Object::Dictionary(ap_dict))) = doc.dereference(ap)
            && let Ok(normal) = ap_dict.get(b"N")
            && let Ok((_, Object::Dictionary(states))) = doc.dereference(normal)
        {
            for (key, _) in states {
                if key != b"Off" {
                    return key.clone();
                }
            }
        }
    }
    b"Yes".to_vec()
}

fn widget_rect(doc: &Document, widget_id: ObjectId) -> (f32, f32) {
    let rect = doc
        .get_dictionary(widget_id)
        .ok()
        .and_then(|d| d.get(b"Rect").ok())
        .and_then(|obj| object_rectangle(doc, obj, 1).ok());
    match rect {
        Some(r) => ((r.right - r.left).max(10.0), (r.top - r.bottom).max(10.0)),
        None => (120.0, 20.0),
    }
}

fn clear_need_appearances(doc: &mut Document) {
    let acro_ref = doc
        .catalog()
        .ok()
        .and_then(|cat| cat.get(b"AcroForm").ok())
        .and_then(|obj| obj.as_reference().ok());
    if let Some(acro_id) = acro_ref {
        if let Ok(acro) = doc.get_dictionary_mut(acro_id) {
            acro.remove(b"NeedAppearances");
        }
    } else if let Ok(cat) = doc.catalog_mut()
        && let Ok(Object::Dictionary(acro)) = cat.get_mut(b"AcroForm")
    {
        acro.remove(b"NeedAppearances");
    }
}

fn build_widget_page_map(doc: &Document) -> BTreeMap<ObjectId, u32> {
    let mut map = BTreeMap::new();
    for (page_number, page_id) in doc.get_pages() {
        let Ok(page) = doc.get_dictionary(page_id) else {
            continue;
        };
        let Ok(annots) = page.get(b"Annots") else {
            continue;
        };
        let Ok((_, Object::Array(items))) = doc.dereference(annots) else {
            continue;
        };
        for item in items {
            if let Ok(id) = item.as_reference() {
                map.insert(id, page_number);
            }
        }
    }
    map
}

fn read_choice_options(doc: &Document, dict: &Dictionary) -> Vec<String> {
    let Ok(opt) = dict.get(b"Opt") else {
        return Vec::new();
    };
    let Ok((_, Object::Array(items))) = doc.dereference(opt) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let (_, resolved) = doc.dereference(item).ok()?;
            match resolved {
                Object::String(bytes, _) => Some(decode_pdf_bytes(bytes)),
                Object::Array(pair) => {
                    let chosen = pair.first()?;
                    let (_, val) = doc.dereference(chosen).ok()?;
                    val.as_str().ok().map(decode_pdf_bytes)
                }
                _ => None,
            }
        })
        .collect()
}

fn read_pdf_text(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<String> {
    let raw = dict.get(key).ok()?;
    let (_, resolved) = doc.dereference(raw).ok()?;
    let bytes = resolved.as_str().ok()?;
    Some(decode_pdf_bytes(bytes))
}

fn decode_pdf_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn pdf_string_object(text: &str) -> Object {
    if text.is_ascii() {
        Object::string_literal(text)
    } else {
        let mut bytes = Vec::with_capacity(2 + text.len() * 2);
        bytes.extend_from_slice(&[0xFE, 0xFF]);
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        Object::String(bytes, StringFormat::Hexadecimal)
    }
}

fn parse_bool_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes" | "on" | "checked"
    )
}
