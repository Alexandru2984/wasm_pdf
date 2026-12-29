mod cms;
mod verify;

use std::collections::BTreeMap;
use std::io::Write;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat, dictionary};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::crop::object_rectangle;
use crate::page_tree::materialize_page_attributes;
use crate::sign::cms::{
    build_cms_detached_signature, generate_self_signed_p256, load_pem_credentials, sha256_hex,
};
use crate::ttf_subset::{embed_subset_font, validate_unicode_text};
use crate::watermark::is_printable_ascii;
use crate::{Error, PdfRect, Result, load_document, validate_input_size};

pub use verify::{
    CertificateSummary, SignatureVerificationReport, VerifiedSignature, verify_signatures,
};

const RESERVED_CMS_BYTES: usize = 8192;
const MAX_FIELD_CHARS: usize = 200;

/// Optional visible signature box drawn on a specific PDF page.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct VisibleSignatureStamp {
    /// 1-based page number where the signature stamp appears.
    pub page: u32,
    /// Stamp bounding box in PDF points (`left < right`, `bottom < top`).
    pub rectangle: PdfRect,
}

/// Configuration for cryptographic PDF signing (`adbe.pkcs7.detached`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct SignOptions {
    /// Display name recorded in `/Name` and in generated self-signed certificates.
    #[serde(default)]
    pub signer_name: String,
    /// Optional organization name (`O=`) when generating a self-signed certificate.
    #[serde(default)]
    pub organization: Option<String>,
    /// Optional signing reason recorded in `/Reason`.
    #[serde(default)]
    pub reason: Option<String>,
    /// Optional signing location recorded in `/Location`.
    #[serde(default)]
    pub location: Option<String>,
    /// Optional contact info recorded in `/ContactInfo`.
    #[serde(default)]
    pub contact_info: Option<String>,
    /// Optional PEM private key (ECDSA P-256 or RSA PKCS#8/PKCS#1/SEC1).
    /// When omitted, an ephemeral self-signed ECDSA P-256 certificate is generated locally.
    #[serde(default)]
    pub private_key_pem: Option<String>,
    /// Optional PEM X.509 certificate (or leaf + intermediate chain) matching `private_key_pem`.
    #[serde(default)]
    pub certificate_pem: Option<String>,
    /// Optional visible signature appearance box.
    #[serde(default)]
    pub visible_stamp: Option<VisibleSignatureStamp>,
    /// Signing UTC timestamp in Unix seconds (supplied by the browser on `wasm32`).
    #[serde(default)]
    pub signing_time_unix: Option<i64>,
}

/// Result returned by [`sign_pdf`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SignResult {
    pub signed_pdf: Vec<u8>,
    pub generated_certificate_pem: Option<String>,
    pub signer_name: String,
    pub algorithm: String,
    pub certificate_sha256: String,
}

/// Cryptographically sign a PDF document using an incremental update and
/// `Adobe.PPKLite` / `adbe.pkcs7.detached` (RFC 5652 CMS `SignedData`).
///
/// Preserves original PDF bytes untouched so prior signatures remain valid.
///
/// # Errors
///
/// Returns an error for invalid options, mismatched PEM key/certificate,
/// invalid visible stamp geometry, encrypted/malformed PDF, or oversized input.
pub fn sign_pdf(document: &[u8], options: &SignOptions) -> Result<SignResult> {
    validate_input_size([document])?;
    validate_options(options)?;

    let signing_time = resolve_signing_time(options.signing_time_unix)?;
    let creds = resolve_credentials(options, signing_time)?;

    let signer_display = if options.signer_name.trim().is_empty() {
        creds.certs[0].tbs_certificate().subject().to_string()
    } else {
        options.signer_name.trim().to_owned()
    };

    let mut doc = load_document(document, 0)?;
    let prev_xref_offset = find_prev_startxref(document)?;
    let uses_xref_stream = prev_xref_is_stream(document, prev_xref_offset);
    let initial_max_id = doc.max_id;

    let (sig_id, catalog_id, modified_existing) =
        prepare_signature_objects(&mut doc, options, &signer_display, signing_time)?;

    let sig_header_fields = format_signature_dict_fields(
        &signer_display,
        options.reason.as_deref(),
        options.location.as_deref(),
        options.contact_info.as_deref(),
        signing_time,
    );

    let (mut signed_pdf, br_placeholder_pos, br_placeholder_len, contents_open, contents_close) =
        append_incremental_update(
            document,
            &doc,
            initial_max_id,
            sig_id,
            &sig_header_fields,
            &modified_existing,
            catalog_id,
            prev_xref_offset,
            uses_xref_stream,
        )?;

    patch_byte_range_and_signature(
        &mut signed_pdf,
        br_placeholder_pos,
        br_placeholder_len,
        contents_open,
        contents_close,
        &creds,
        signing_time,
    )?;

    let cert_fingerprint = sha256_hex(&creds.certs_der[0]);
    Ok(SignResult {
        signed_pdf,
        generated_certificate_pem: creds.generated_cert_pem,
        signer_name: signer_display,
        algorithm: creds.key.algorithm_name().to_owned(),
        certificate_sha256: cert_fingerprint,
    })
}

fn resolve_credentials(
    options: &SignOptions,
    signing_time: OffsetDateTime,
) -> Result<cms::SigningCredentials> {
    let key_pem = options
        .private_key_pem
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cert_pem = options
        .certificate_pem
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (key_pem, cert_pem) {
        (Some(key), Some(cert)) => load_pem_credentials(key, cert),
        (None, None) => {
            let cn = if options.signer_name.trim().is_empty() {
                "PDF Editor Local Signer"
            } else {
                options.signer_name.trim()
            };
            generate_self_signed_p256(cn, options.organization.as_deref(), signing_time)
        }
        _ => Err(Error::InvalidSignature {
            reason: "provide both a private key PEM and a matching certificate PEM, or leave both empty to generate a self-signed certificate".to_owned(),
        }),
    }
}

fn prepare_signature_objects(
    doc: &mut Document,
    options: &SignOptions,
    signer_display: &str,
    signing_time: OffsetDateTime,
) -> Result<(ObjectId, ObjectId, Vec<ObjectId>)> {
    let pages = doc.get_pages();
    let page_count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let target_page_num = options.visible_stamp.map_or(1, |s| s.page);
    let Some(&page_id) = pages.get(&target_page_num) else {
        return Err(Error::InvalidPageRange {
            start: target_page_num,
            end: target_page_num,
            page_count,
        });
    };

    let (widget_rect, ap_stream_id) = if let Some(stamp) = options.visible_stamp {
        validate_stamp_bounds(doc, page_id, stamp)?;
        let ap_id = build_visible_appearance(
            doc,
            stamp.rectangle,
            signer_display,
            options.reason.as_deref(),
            signing_time,
        )?;
        (stamp.rectangle, Some(ap_id))
    } else {
        (
            PdfRect {
                left: 0.0,
                bottom: 0.0,
                right: 0.0,
                top: 0.0,
            },
            None,
        )
    };

    let sig_id = doc.new_object_id();
    let sig_field_name = next_signature_field_name(doc);
    let mut widget_dict = dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Sig",
        "T" => pdf_text_object(&sig_field_name),
        "V" => sig_id,
        "P" => page_id,
        "F" => 132_i64,
        "Rect" => vec![
            Object::Real(widget_rect.left),
            Object::Real(widget_rect.bottom),
            Object::Real(widget_rect.right),
            Object::Real(widget_rect.top),
        ],
    };
    if let Some(ap_id) = ap_stream_id {
        widget_dict.set("AP", dictionary! { "N" => ap_id });
    }
    let widget_id = doc.add_object(Object::Dictionary(widget_dict));

    let mut modified_existing = Vec::new();
    attach_widget_to_page(doc, page_id, widget_id, &mut modified_existing)?;
    let catalog_id = attach_widget_to_acroform(doc, widget_id, &mut modified_existing)?;
    Ok((sig_id, catalog_id, modified_existing))
}

fn patch_byte_range_and_signature(
    signed_pdf: &mut [u8],
    br_placeholder_pos: usize,
    br_placeholder_len: usize,
    contents_open: usize,
    contents_close: usize,
    creds: &cms::SigningCredentials,
    signing_time: OffsetDateTime,
) -> Result<()> {
    let after_contents = contents_close + 1;
    let tail_len = signed_pdf.len() - after_contents;
    let br_text = format!("[0 {contents_open} {after_contents} {tail_len}]");
    if br_text.len() > br_placeholder_len {
        return Err(Error::InvalidSignature {
            reason: "PDF size exceeds /ByteRange placeholder width".to_owned(),
        });
    }
    let mut br_padded = br_text.into_bytes();
    br_padded.resize(br_placeholder_len, b' ');
    signed_pdf[br_placeholder_pos..br_placeholder_pos + br_placeholder_len]
        .copy_from_slice(&br_padded);

    let mut hasher = Sha256::new();
    hasher.update(&signed_pdf[..contents_open]);
    hasher.update(&signed_pdf[after_contents..]);
    let doc_hash: [u8; 32] = hasher.finalize().into();

    let cms_der = build_cms_detached_signature(&doc_hash, creds, signing_time)?;
    if cms_der.len() > RESERVED_CMS_BYTES {
        return Err(Error::InvalidSignature {
            reason: format!(
                "CMS signature ({} bytes) exceeded reserved {RESERVED_CMS_BYTES} byte /Contents slot",
                cms_der.len()
            ),
        });
    }

    let hex_start = contents_open + 1;
    for (idx, byte) in cms_der.iter().enumerate() {
        signed_pdf[hex_start + idx * 2] = hex_nibble(byte >> 4);
        signed_pdf[hex_start + idx * 2 + 1] = hex_nibble(byte & 0x0F);
    }
    Ok(())
}

fn validate_options(options: &SignOptions) -> Result<()> {
    for (label, value) in [
        ("signer_name", Some(options.signer_name.as_str())),
        ("organization", options.organization.as_deref()),
        ("reason", options.reason.as_deref()),
        ("location", options.location.as_deref()),
        ("contact_info", options.contact_info.as_deref()),
    ] {
        if let Some(text) = value {
            if text.chars().count() > MAX_FIELD_CHARS {
                return Err(Error::InvalidSignature {
                    reason: format!("{label} exceeds {MAX_FIELD_CHARS} characters"),
                });
            }
            if text.chars().any(char::is_control) {
                return Err(Error::InvalidSignature {
                    reason: format!("{label} must not contain control characters"),
                });
            }
        }
    }
    Ok(())
}

fn resolve_signing_time(unix_seconds: Option<i64>) -> Result<OffsetDateTime> {
    if let Some(ts) = unix_seconds {
        return OffsetDateTime::from_unix_timestamp(ts).map_err(|error| Error::InvalidSignature {
            reason: format!("invalid signing_time_unix timestamp: {error}"),
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Ok(OffsetDateTime::now_utc())
    }
    #[cfg(target_arch = "wasm32")]
    {
        // Deterministic fallback if browser caller omitted signing_time_unix.
        OffsetDateTime::from_unix_timestamp(1_767_225_600).map_err(|error| {
            Error::InvalidSignature {
                reason: error.to_string(),
            }
        })
    }
}

fn validate_stamp_bounds(
    doc: &Document,
    page_id: ObjectId,
    stamp: VisibleSignatureStamp,
) -> Result<()> {
    let rect = stamp.rectangle;
    if !rect.left.is_finite()
        || !rect.bottom.is_finite()
        || !rect.right.is_finite()
        || !rect.top.is_finite()
        || rect.right - rect.left < 40.0
        || rect.top - rect.bottom < 20.0
    {
        return Err(Error::InvalidSignature {
            reason: "visible signature rectangle must be at least 40×20 PDF points".to_owned(),
        });
    }
    let page = doc
        .get_dictionary(page_id)
        .map_err(|error| Error::InvalidPage {
            page_number: stamp.page,
            reason: error.to_string(),
        })?;
    let materialized = materialize_page_attributes(doc, page);
    let media_box = materialized
        .get(b"MediaBox")
        .map_err(|error| Error::InvalidPage {
            page_number: stamp.page,
            reason: error.to_string(),
        })
        .and_then(|val| object_rectangle(doc, val, stamp.page))?;
    if rect.left < media_box.left
        || rect.bottom < media_box.bottom
        || rect.right > media_box.right
        || rect.top > media_box.top
    {
        return Err(Error::InvalidSignature {
            reason: "visible signature rectangle must fit inside the page MediaBox".to_owned(),
        });
    }
    Ok(())
}

fn build_visible_appearance(
    doc: &mut Document,
    rect: PdfRect,
    signer_name: &str,
    reason: Option<&str>,
    signing_time: OffsetDateTime,
) -> Result<ObjectId> {
    let w = (rect.right - rect.left).max(40.0);
    let h = (rect.top - rect.bottom).max(20.0);
    let date_str = format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        signing_time.year(),
        u8::from(signing_time.month()),
        signing_time.day(),
        signing_time.hour(),
        signing_time.minute(),
    );

    let mut lines = vec![
        "Semnat digital".to_owned(),
        signer_name.chars().take(48).collect::<String>(),
    ];
    if let Some(reason_text) = reason
        && !reason_text.trim().is_empty()
    {
        lines.push(format!(
            "Motiv: {}",
            reason_text.trim().chars().take(42).collect::<String>()
        ));
    }
    lines.push(date_str);

    let combined = lines.join(" ");
    let needs_unicode = !is_printable_ascii(&combined);
    let (font_id, unicode_font) = if needs_unicode {
        validate_unicode_text(&combined)?;
        let embedded = embed_subset_font(doc, [combined.as_str()])?;
        (embedded.font_id, Some(embedded))
    } else {
        let fid = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        (fid, None)
    };

    let mut ops = stamp_box_operations(w, h);
    let line_count = f32::from(u16::try_from(lines.len()).unwrap_or(4));
    let font_size = ((h - 10.0) / (line_count * 1.35)).clamp(6.5, 11.0);
    let line_step = font_size * 1.3;
    let mut cursor_y = h - 6.0 - font_size;

    for line in &lines {
        let text_obj = match &unicode_font {
            Some(font) => font.encode_text(line),
            None => Object::string_literal(line.as_str()),
        };
        ops.push(Operation::new("BT", vec![]));
        ops.push(Operation::new("Tf", vec!["SigF1".into(), font_size.into()]));
        ops.push(Operation::new("Td", vec![10.0_f32.into(), cursor_y.into()]));
        ops.push(Operation::new("Tj", vec![text_obj]));
        ops.push(Operation::new("ET", vec![]));
        cursor_y -= line_step;
    }
    ops.push(Operation::new("Q", vec![]));

    let content_bytes = Content { operations: ops }
        .encode()
        .map_err(|error| Error::WriteFailed(error.to_string()))?;
    let ap_stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.0_f32.into(), 0.0_f32.into(), w.into(), h.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "SigF1" => font_id },
            },
        },
        content_bytes,
    );
    Ok(doc.add_object(Object::Stream(ap_stream)))
}

fn stamp_box_operations(w: f32, h: f32) -> Vec<Operation> {
    vec![
        Operation::new("q", vec![]),
        Operation::new(
            "rg",
            vec![0.97_f32.into(), 0.98_f32.into(), 0.95_f32.into()],
        ),
        Operation::new(
            "re",
            vec![
                0.5_f32.into(),
                0.5_f32.into(),
                (w - 1.0).into(),
                (h - 1.0).into(),
            ],
        ),
        Operation::new("f", vec![]),
        Operation::new(
            "RG",
            vec![0.12_f32.into(), 0.16_f32.into(), 0.11_f32.into()],
        ),
        Operation::new("w", vec![1.0_f32.into()]),
        Operation::new(
            "re",
            vec![
                0.5_f32.into(),
                0.5_f32.into(),
                (w - 1.0).into(),
                (h - 1.0).into(),
            ],
        ),
        Operation::new("S", vec![]),
        Operation::new(
            "rg",
            vec![0.12_f32.into(), 0.16_f32.into(), 0.11_f32.into()],
        ),
        Operation::new(
            "re",
            vec![
                0.5_f32.into(),
                0.5_f32.into(),
                4.5_f32.into(),
                (h - 1.0).into(),
            ],
        ),
        Operation::new("f", vec![]),
    ]
}

fn attach_widget_to_page(
    doc: &mut Document,
    page_id: ObjectId,
    widget_id: ObjectId,
    modified_existing: &mut Vec<ObjectId>,
) -> Result<()> {
    let annots_ref = doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|page| page.get(b"Annots").ok())
        .and_then(|obj| obj.as_reference().ok());

    if let Some(arr_id) = annots_ref
        && let Ok(Object::Array(arr)) = doc.get_object_mut(arr_id)
    {
        arr.push(Object::Reference(widget_id));
        modified_existing.push(arr_id);
        return Ok(());
    }

    let page = doc
        .get_dictionary_mut(page_id)
        .map_err(|error| Error::WriteFailed(error.to_string()))?;
    match page.get_mut(b"Annots") {
        Ok(Object::Array(arr)) => arr.push(Object::Reference(widget_id)),
        _ => page.set("Annots", Object::Array(vec![Object::Reference(widget_id)])),
    }
    modified_existing.push(page_id);
    Ok(())
}

fn attach_widget_to_acroform(
    doc: &mut Document,
    widget_id: ObjectId,
    modified_existing: &mut Vec<ObjectId>,
) -> Result<ObjectId> {
    let catalog_id = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|error| Error::InvalidPdf {
            input_index: 0,
            reason: format!("missing catalog /Root: {error}"),
        })?;

    let acro_ref = doc
        .get_dictionary(catalog_id)
        .ok()
        .and_then(|cat| cat.get(b"AcroForm").ok())
        .and_then(|obj| obj.as_reference().ok());

    if let Some(acro_id) = acro_ref {
        let fields_ref = doc
            .get_dictionary(acro_id)
            .ok()
            .and_then(|acro| acro.get(b"Fields").ok())
            .and_then(|obj| obj.as_reference().ok());
        if let Some(fid) = fields_ref
            && let Ok(Object::Array(fields)) = doc.get_object_mut(fid)
        {
            fields.push(Object::Reference(widget_id));
            modified_existing.push(fid);
        } else if let Ok(acro) = doc.get_dictionary_mut(acro_id) {
            match acro.get_mut(b"Fields") {
                Ok(Object::Array(fields)) => fields.push(Object::Reference(widget_id)),
                _ => acro.set("Fields", Object::Array(vec![Object::Reference(widget_id)])),
            }
        }
        if let Ok(acro) = doc.get_dictionary_mut(acro_id) {
            acro.set("SigFlags", Object::Integer(3));
        }
        modified_existing.push(acro_id);
        return Ok(catalog_id);
    }

    let catalog = doc
        .get_dictionary_mut(catalog_id)
        .map_err(|error| Error::WriteFailed(error.to_string()))?;
    match catalog.get_mut(b"AcroForm") {
        Ok(Object::Dictionary(acro)) => {
            acro.set("SigFlags", Object::Integer(3));
            match acro.get_mut(b"Fields") {
                Ok(Object::Array(fields)) => fields.push(Object::Reference(widget_id)),
                _ => acro.set("Fields", Object::Array(vec![Object::Reference(widget_id)])),
            }
        }
        _ => {
            catalog.set(
                "AcroForm",
                Object::Dictionary(dictionary! {
                    "SigFlags" => 3_i64,
                    "Fields" => vec![Object::Reference(widget_id)],
                }),
            );
        }
    }
    modified_existing.push(catalog_id);
    Ok(catalog_id)
}

fn next_signature_field_name(doc: &Document) -> String {
    let existing = doc
        .objects
        .values()
        .filter(|obj| {
            obj.as_dict()
                .ok()
                .and_then(|d| d.get(b"FT").ok())
                .and_then(|v| v.as_name().ok())
                == Some(b"Sig")
        })
        .count();
    format!("Signature{}", existing + 1)
}

#[allow(clippy::too_many_arguments)]
fn append_incremental_update(
    original: &[u8],
    doc: &Document,
    initial_max_id: u32,
    sig_id: ObjectId,
    sig_extra_fields: &[u8],
    modified_existing: &[ObjectId],
    catalog_id: ObjectId,
    prev_xref_offset: usize,
    uses_xref_stream: bool,
) -> Result<(Vec<u8>, usize, usize, usize, usize)> {
    let mut out = Vec::with_capacity(original.len() + RESERVED_CMS_BYTES * 2 + 4096);
    out.extend_from_slice(original);
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }

    let mut offsets: BTreeMap<u32, (usize, u16)> = BTreeMap::new();

    // 1. Write the signature dictionary object with fixed placeholders.
    let sig_offset = out.len();
    offsets.insert(sig_id.0, (sig_offset, sig_id.1));
    let _ = write!(
        out,
        "{} {} obj\n<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached ",
        sig_id.0, sig_id.1
    );
    out.extend_from_slice(sig_extra_fields);
    out.extend_from_slice(b"/ByteRange ");
    let br_placeholder = b"[0 0000000000 0000000000 0000000000]";
    let br_pos = out.len();
    out.extend_from_slice(br_placeholder);
    out.extend_from_slice(b" /Contents ");
    let contents_open = out.len();
    out.push(b'<');
    out.resize(out.len() + RESERVED_CMS_BYTES * 2, b'0');
    let contents_close = out.len();
    out.push(b'>');
    out.extend_from_slice(b" >>\nendobj\n");

    // 2. Write all newly added objects (except sig_id) and modified existing objects.
    let mut ids_to_write: Vec<ObjectId> = doc
        .objects
        .keys()
        .copied()
        .filter(|&id| id.0 > initial_max_id && id != sig_id)
        .collect();
    for &id in modified_existing {
        if id != sig_id && !ids_to_write.contains(&id) {
            ids_to_write.push(id);
        }
    }
    ids_to_write.sort_unstable();

    for id in ids_to_write {
        let Some(obj) = doc.objects.get(&id) else {
            continue;
        };
        offsets.insert(id.0, (out.len(), id.1));
        let _ = writeln!(out, "{} {} obj", id.0, id.1);
        write_pdf_object(&mut out, obj);
        out.extend_from_slice(b"\nendobj\n");
    }

    let xref_offset = out.len();
    let max_obj_num = offsets
        .keys()
        .next_back()
        .copied()
        .unwrap_or(doc.max_id)
        .max(doc.max_id);

    if uses_xref_stream {
        let xref_id = (max_obj_num + 1, 0_u16);
        let new_size = xref_id.0 + 1;
        offsets.insert(xref_id.0, (xref_offset, 0));
        write_incremental_xref_stream(
            &mut out,
            xref_id,
            new_size,
            &offsets,
            doc,
            catalog_id,
            prev_xref_offset,
        )?;
    } else {
        let new_size = max_obj_num + 1;
        write_incremental_xref_table(
            &mut out,
            new_size,
            &offsets,
            doc,
            catalog_id,
            prev_xref_offset,
        );
    }

    let _ = write!(out, "startxref\n{xref_offset}\n%%EOF\n");
    Ok((
        out,
        br_pos,
        br_placeholder.len(),
        contents_open,
        contents_close,
    ))
}

fn write_incremental_xref_table(
    out: &mut Vec<u8>,
    new_size: u32,
    offsets: &BTreeMap<u32, (usize, u16)>,
    doc: &Document,
    catalog_id: ObjectId,
    prev_xref_offset: usize,
) {
    out.extend_from_slice(b"xref\n");
    for (start_id, entries) in group_consecutive_xref(offsets) {
        let _ = writeln!(out, "{start_id} {}", entries.len());
        for (offset, generation) in entries {
            let _ = writeln!(out, "{offset:010} {generation:05} n ");
        }
    }
    let _ = write!(
        out,
        "trailer\n<< /Size {new_size} /Root {} {} R /Prev {prev_xref_offset}",
        catalog_id.0, catalog_id.1
    );
    copy_optional_trailer_entries(out, doc);
    out.extend_from_slice(b" >>\n");
}

fn write_incremental_xref_stream(
    out: &mut Vec<u8>,
    xref_id: ObjectId,
    new_size: u32,
    offsets: &BTreeMap<u32, (usize, u16)>,
    doc: &Document,
    catalog_id: ObjectId,
    prev_xref_offset: usize,
) -> Result<()> {
    let groups = group_consecutive_xref(offsets);
    let mut index_arr = Vec::new();
    let mut stream_data = Vec::new();
    for (start_id, entries) in groups {
        index_arr.push(Object::Integer(i64::from(start_id)));
        index_arr.push(Object::Integer(i64::try_from(entries.len()).unwrap_or(0)));
        for (offset, generation) in entries {
            let off_u32 = u32::try_from(offset)
                .map_err(|_| Error::WriteFailed("PDF offset exceeds 4 GiB".to_owned()))?;
            stream_data.push(1_u8); // type 1: normal uncompressed object
            stream_data.extend_from_slice(&off_u32.to_be_bytes());
            stream_data.extend_from_slice(&generation.to_be_bytes());
        }
    }

    let mut dict = dictionary! {
        "Type" => "XRef",
        "Size" => i64::from(new_size),
        "W" => vec![1_i64.into(), 4_i64.into(), 2_i64.into()],
        "Index" => Object::Array(index_arr),
        "Root" => Object::Reference(catalog_id),
        "Prev" => i64::try_from(prev_xref_offset).unwrap_or(0),
        "Length" => i64::try_from(stream_data.len()).unwrap_or(0),
    };
    if let Ok(info) = doc.trailer.get(b"Info") {
        dict.set("Info", info.clone());
    }
    if let Ok(id_val) = doc.trailer.get(b"ID") {
        dict.set("ID", id_val.clone());
    }
    let _ = writeln!(out, "{} {} obj", xref_id.0, xref_id.1);
    write_pdf_object(out, &Object::Stream(Stream::new(dict, stream_data)));
    out.extend_from_slice(b"\nendobj\n");
    Ok(())
}

fn copy_optional_trailer_entries(out: &mut Vec<u8>, doc: &Document) {
    if let Ok(info) = doc.trailer.get(b"Info") {
        out.extend_from_slice(b" /Info ");
        write_pdf_object(out, info);
    }
    if let Ok(id_val) = doc.trailer.get(b"ID") {
        out.extend_from_slice(b" /ID ");
        write_pdf_object(out, id_val);
    }
}

fn group_consecutive_xref(offsets: &BTreeMap<u32, (usize, u16)>) -> Vec<(u32, Vec<(usize, u16)>)> {
    let mut groups: Vec<(u32, Vec<(usize, u16)>)> = Vec::new();
    for (&id, &entry) in offsets {
        if let Some((start, items)) = groups.last_mut()
            && *start + u32::try_from(items.len()).unwrap_or(0) == id
        {
            items.push(entry);
            continue;
        }
        groups.push((id, vec![entry]));
    }
    groups
}

fn format_signature_dict_fields(
    signer_name: &str,
    reason: Option<&str>,
    location: Option<&str>,
    contact_info: Option<&str>,
    signing_time: OffsetDateTime,
) -> Vec<u8> {
    let mut buf = Vec::new();
    let pdf_date = format!(
        "D:{:04}{:02}{:02}{:02}{:02}{:02}Z",
        signing_time.year(),
        u8::from(signing_time.month()),
        signing_time.day(),
        signing_time.hour(),
        signing_time.minute(),
        signing_time.second(),
    );
    buf.extend_from_slice(b"/M ");
    write_pdf_object(&mut buf, &Object::string_literal(pdf_date));
    buf.push(b' ');

    for (key, value) in [
        ("Name", Some(signer_name)),
        ("Reason", reason),
        ("Location", location),
        ("ContactInfo", contact_info),
    ] {
        if let Some(text) = value
            && !text.trim().is_empty()
        {
            let _ = write!(buf, "/{key} ");
            write_pdf_object(&mut buf, &pdf_text_object(text.trim()));
            buf.push(b' ');
        }
    }
    buf
}

fn pdf_text_object(text: &str) -> Object {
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

fn find_prev_startxref(document: &[u8]) -> Result<usize> {
    let needle = b"startxref";
    let start = document
        .windows(needle.len())
        .rposition(|window| window == needle)
        .ok_or_else(|| Error::InvalidPdf {
            input_index: 0,
            reason: "could not locate startxref marker in PDF".to_owned(),
        })?;
    let after = &document[start + needle.len()..];
    let digits: String = after
        .iter()
        .skip_while(|b| b.is_ascii_whitespace())
        .take_while(|b| b.is_ascii_digit())
        .map(|&b| char::from(b))
        .collect();
    digits.parse::<usize>().map_err(|_| Error::InvalidPdf {
        input_index: 0,
        reason: "invalid startxref byte offset".to_owned(),
    })
}

fn prev_xref_is_stream(document: &[u8], offset: usize) -> bool {
    let Some(slice) = document.get(offset..) else {
        return false;
    };
    let trimmed = slice
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map_or(&[][..], |pos| &slice[pos..]);
    !trimmed.starts_with(b"xref")
}

fn write_pdf_object(out: &mut Vec<u8>, object: &Object) {
    match object {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Boolean(value) => out.extend_from_slice(if *value { b"true" } else { b"false" }),
        Object::Integer(value) => {
            let _ = write!(out, "{value}");
        }
        Object::Real(value) => {
            let _ = write!(out, "{value}");
        }
        Object::Name(bytes) => {
            out.push(b'/');
            for &b in bytes {
                if (0x21..=0x7E).contains(&b) && !b"#()<>[]{}/%".contains(&b) {
                    out.push(b);
                } else {
                    let _ = write!(out, "#{b:02X}");
                }
            }
        }
        Object::String(bytes, StringFormat::Hexadecimal) => {
            out.push(b'<');
            for &b in bytes {
                out.push(hex_nibble(b >> 4));
                out.push(hex_nibble(b & 0x0F));
            }
            out.push(b'>');
        }
        Object::String(bytes, StringFormat::Literal) => {
            out.push(b'(');
            for &b in bytes {
                match b {
                    b'\\' | b'(' | b')' => {
                        out.push(b'\\');
                        out.push(b);
                    }
                    b'\n' => out.extend_from_slice(b"\\n"),
                    b'\r' => out.extend_from_slice(b"\\r"),
                    _ => out.push(b),
                }
            }
            out.push(b')');
        }
        Object::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                write_pdf_object(out, item);
            }
            out.push(b']');
        }
        Object::Dictionary(dict) => write_pdf_dict(out, dict),
        Object::Stream(stream) => {
            let mut dict = stream.dict.clone();
            dict.set(
                "Length",
                Object::Integer(i64::try_from(stream.content.len()).unwrap_or(0)),
            );
            write_pdf_dict(out, &dict);
            out.extend_from_slice(b"\nstream\n");
            out.extend_from_slice(&stream.content);
            out.extend_from_slice(b"\nendstream");
        }
        Object::Reference(id) => {
            let _ = write!(out, "{} {} R", id.0, id.1);
        }
    }
}

fn write_pdf_dict(out: &mut Vec<u8>, dict: &Dictionary) {
    out.extend_from_slice(b"<< ");
    for (key, value) in dict {
        write_pdf_object(out, &Object::Name(key.clone()));
        out.push(b' ');
        write_pdf_object(out, value);
        out.push(b' ');
    }
    out.extend_from_slice(b">>");
}

const fn hex_nibble(nibble: u8) -> u8 {
    match nibble {
        0..=9 => b'0' + nibble,
        10..=15 => b'A' + (nibble - 10),
        _ => b'0',
    }
}
