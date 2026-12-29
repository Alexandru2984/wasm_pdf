mod common;

use common::{document_with_pages, normalize_text};
use lopdf::content::Content;
use lopdf::{Document, Object};
use pdf_engine::{Error, PageRange, WatermarkOptions, watermark};
use pretty_assertions::assert_eq;

fn options() -> WatermarkOptions {
    WatermarkOptions {
        text: "CONFIDENTIAL".to_owned(),
        x: 100.0,
        y: 400.0,
        font_size: 42.0,
        rotation_degrees: 35.0,
        opacity: 0.25,
    }
}

#[test]
fn watermarks_selected_pages_as_page_content() {
    let source = document_with_pages(&["one", "two"]);
    let bytes = watermark(&source, &[PageRange { start: 2, end: 2 }], &options())
        .expect("selected page should be watermarked");
    let output = Document::load_mem(&bytes).expect("output should be a PDF");
    let pages = output.get_pages();
    let first = Content::decode(&output.get_page_content(pages[&1])).expect("page 1 content");
    let second = Content::decode(&output.get_page_content(pages[&2])).expect("page 2 content");

    assert!(
        !first
            .operations
            .iter()
            .any(|operation| operation.operator == "gs")
    );
    assert!(
        second
            .operations
            .iter()
            .any(|operation| operation.operator == "gs")
    );
    assert!(second.operations.iter().any(|operation| {
        operation.operator == "Tj"
            && operation
                .operands
                .first()
                .and_then(|operand| operand.as_str().ok())
                == Some(b"CONFIDENTIAL".as_slice())
    }));
    assert_eq!(
        normalize_text(&output.extract_text(&[1]).expect("text extraction")),
        "one"
    );
    assert!(
        normalize_text(&output.extract_text(&[2]).expect("text extraction"))
            .contains("CONFIDENTIAL")
    );
}

#[test]
fn embeds_subsetted_unicode_font_for_romanian_and_european_watermarks() {
    let source = document_with_pages(&["pagina"]);
    let mut unicode_options = options();
    unicode_options.text = "CONFIDENȚIAL · ȘTEFAN © 2026 €".to_owned();

    let bytes = watermark(&source, &[], &unicode_options).expect("Unicode watermark should work");
    let output = Document::load_mem(&bytes).expect("output should be a valid PDF");

    // Verify a Type0 + CIDFontType2 + compact subsetted FontFile2 stream was embedded.
    let mut found_type0 = false;
    let mut found_cid = false;
    let mut font_file_size = None;
    for object in output.objects.values() {
        if let Object::Dictionary(dict) = object {
            if dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type0") {
                found_type0 = true;
                assert!(dict.get(b"ToUnicode").is_ok());
            }
            if dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"CIDFontType2") {
                found_cid = true;
            }
            if let Ok(font_file_ref) = dict.get(b"FontFile2")
                && let Ok((_, Object::Stream(stream))) = output.dereference(font_file_ref)
            {
                font_file_size = Some(stream.content.len());
            }
        }
    }
    assert!(found_type0, "expected embedded Type0 font");
    assert!(found_cid, "expected embedded CIDFontType2 descendant");
    let embedded_size = font_file_size.expect("expected FontFile2 stream");
    assert!(
        embedded_size > 1_000 && embedded_size < 16_000,
        "subsetted compressed TTF should stay compact (got {embedded_size} bytes)"
    );

    let extracted = normalize_text(&output.extract_text(&[1]).expect("Unicode text extraction"));
    assert!(
        extracted.contains("CONFIDENȚIAL"),
        "expected ToUnicode CMap roundtrip for Romanian diacritics, got: {extracted:?}"
    );
    assert!(
        extracted.contains("ȘTEFAN"),
        "expected comma-below S roundtrip, got: {extracted:?}"
    );
}

#[test]
fn rejects_unsupported_codepoints_control_chars_and_invalid_opacity() {
    let source = document_with_pages(&["one"]);
    let mut invalid = options();
    invalid.text = "bad\nline".to_owned();
    assert!(matches!(
        watermark(&source, &[], &invalid),
        Err(Error::InvalidWatermark { .. })
    ));

    invalid.text = "unsupported 🚀".to_owned();
    assert!(matches!(
        watermark(&source, &[], &invalid),
        Err(Error::InvalidWatermark { .. })
    ));

    invalid.text = "valid".to_owned();
    invalid.opacity = 0.0;
    assert_eq!(
        watermark(&source, &[], &invalid),
        Err(Error::InvalidWatermark {
            reason: "opacity must be greater than 0 and at most 1".to_owned(),
        })
    );
}
