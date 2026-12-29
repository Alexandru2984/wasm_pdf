mod common;

use common::{document_with_pages, normalize_text};
use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, Stream, dictionary};
use pdf_engine::{
    Error, ImagesToPdfOptions, PageRange, PdfRect, RedactionRegion, extract_images, images_to_pdf,
    redact,
};
use pretty_assertions::assert_eq;

fn build_redaction_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let page_tree_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let content = Content {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 12.into()]),
            Operation::new(
                "Tm",
                vec![
                    1.into(),
                    0.into(),
                    0.into(),
                    1.into(),
                    72.into(),
                    720.into(),
                ],
            ),
            Operation::new("Tj", vec![Object::string_literal("PUBLIC_HEADER")]),
            Operation::new(
                "Tm",
                vec![
                    1.into(),
                    0.into(),
                    0.into(),
                    1.into(),
                    72.into(),
                    600.into(),
                ],
            ),
            Operation::new(
                "TJ",
                vec![Object::Array(vec![
                    Object::string_literal("Prefix "),
                    Object::string_literal("SECRET_SSN_999"),
                    Object::string_literal(" Suffix"),
                ])],
            ),
            Operation::new("ET", vec![]),
        ],
    };
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        content.encode().expect("encode"),
    ));
    let secret_annot_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Contents" => Object::string_literal("SECRET_NOTE"),
        "Rect" => vec![115.into(), 592.into(), 230.into(), 616.into()],
    });
    let public_annot_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![72.into(), 400.into(), 180.into(), 420.into()],
    });
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => page_tree_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => resources_id,
        "Contents" => content_id,
        "Annots" => vec![secret_annot_id.into(), public_annot_id.into()],
    });
    doc.objects.insert(
        page_tree_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page_id)],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => page_tree_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut source = Vec::new();
    doc.save_to(&mut source).expect("save");
    source
}

#[test]
fn redacts_overlapping_text_and_annotations_while_preserving_other_content() {
    let source = build_redaction_fixture();

    // Redact only the middle segment around x=125..215, y=590..620.
    let redacted = redact(
        &source,
        &[RedactionRegion {
            page: 1,
            rectangle: PdfRect {
                left: 125.0,
                bottom: 590.0,
                right: 215.0,
                top: 620.0,
            },
        }],
    )
    .expect("redaction should succeed");

    let output = Document::load_mem(&redacted).expect("redacted PDF should load");
    let extracted = normalize_text(&output.extract_text(&[1]).expect("extract text"));
    assert!(extracted.contains("PUBLIC_HEADER"), "got: {extracted:?}");
    assert!(extracted.contains("Prefix"), "got: {extracted:?}");
    assert!(extracted.contains("Suffix"), "got: {extracted:?}");
    assert!(
        !extracted.contains("SECRET_SSN_999"),
        "secret text must be physically removed, got: {extracted:?}"
    );

    // Ensure zero decompressed streams or dictionaries still carry SECRET strings.
    let out_page = output.get_pages()[&1];
    let page_stream = output.get_page_content(out_page);
    assert!(
        !String::from_utf8_lossy(&page_stream).contains("SECRET_SSN_999"),
        "raw page stream still contained secret bytes"
    );
    let annots = output
        .get_dictionary(out_page)
        .expect("page")
        .get(b"Annots")
        .expect("public annotation should remain")
        .as_array()
        .expect("array");
    assert_eq!(annots.len(), 1);
    assert!(
        !String::from_utf8_lossy(&redacted).contains("SECRET_NOTE"),
        "pruned secret annotation must not remain in output PDF"
    );
}

#[test]
fn rejects_invalid_redaction_regions() {
    let source = document_with_pages(&["one"]);
    assert!(matches!(
        redact(&source, &[]),
        Err(Error::InvalidRedaction { .. })
    ));
    assert!(matches!(
        redact(
            &source,
            &[RedactionRegion {
                page: 2,
                rectangle: PdfRect {
                    left: 10.0,
                    bottom: 10.0,
                    right: 100.0,
                    top: 100.0,
                },
            }],
        ),
        Err(Error::InvalidPageRange { .. })
    ));
}

#[test]
fn extracts_embedded_jpeg_and_png_images_roundtrip() {
    let png = include_bytes!("../../../apps/frontend/static/icon-192.png").to_vec();
    // Minimal JPEG with SOF0 64x64 RGB
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08];
    jpg.extend_from_slice(&64_u16.to_be_bytes());
    jpg.extend_from_slice(&64_u16.to_be_bytes());
    jpg.extend_from_slice(&[3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
    jpg.extend_from_slice(&[
        0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0xFF, 0xD9,
    ]);

    let pdf = images_to_pdf(&[jpg.clone(), png], &ImagesToPdfOptions::default())
        .expect("images_to_pdf should succeed");

    let all = extract_images(&pdf, &[]).expect("extract all images");
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].mime_type, "image/jpeg");
    assert_eq!(all[0].bytes, jpg);
    assert_eq!(all[0].width, 64);
    assert_eq!(all[0].height, 64);

    assert_eq!(all[1].mime_type, "image/png");
    assert_eq!(all[1].width, 192);
    assert_eq!(all[1].height, 192);
    assert!(all[1].bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    // Re-feeding the extracted PNG back into images_to_pdf verifies valid PNG encoding!
    let roundtrip = images_to_pdf(&[all[1].bytes.clone()], &ImagesToPdfOptions::default())
        .expect("extracted PNG must be valid and re-decodable");
    assert!(!roundtrip.is_empty());

    // Page range filter extracts only page 2.
    let only_p2 =
        extract_images(&pdf, &[PageRange { start: 2, end: 2 }]).expect("extract page 2 only");
    assert_eq!(only_p2.len(), 1);
    assert_eq!(only_p2[0].page_number, 2);

    // Text-only PDF returns NoExtractableImages.
    let text_only = document_with_pages(&["no images here"]);
    assert_eq!(
        extract_images(&text_only, &[]),
        Err(Error::NoExtractableImages)
    );
}
