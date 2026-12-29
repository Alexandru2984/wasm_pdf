use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use pdf_engine::{
    EncryptOptions, Error, PageRange, PdfRect, RedactionRegion, RenderOptions, WatermarkOptions,
    encrypt_pdf, redact, render_pages, watermark,
};

fn sample_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let tree_id = doc.new_object_id();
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
            Operation::new("Tf", vec!["F1".into(), 24.into()]),
            Operation::new("Td", vec![72.into(), 720.into()]),
            Operation::new("Tj", vec![Object::string_literal("Render Preview Test")]),
            Operation::new("ET", vec![]),
        ],
    };
    let content_id = doc.add_object(Stream::new(Dictionary::new(), content.encode().unwrap()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => tree_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => resources_id,
        "Contents" => content_id,
    });
    doc.objects.insert(
        tree_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => tree_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn renders_pdf_pages_to_png_with_watermark_and_thumbnail_bounds() {
    let base = sample_pdf();
    let marked = watermark(
        &base,
        &[],
        &WatermarkOptions {
            text: "ȘTEFAN".to_owned(),
            x: 120.0,
            y: 400.0,
            font_size: 48.0,
            rotation_degrees: 0.0,
            opacity: 0.7,
        },
    )
    .expect("unicode watermark should succeed");

    // Thumbnail render bounded to 200px longest edge.
    let thumbs = render_pages(
        &marked,
        &[PageRange { start: 1, end: 1 }],
        &RenderOptions {
            dpi: 72.0,
            max_dimension_px: Some(200),
            transparent_background: false,
        },
    )
    .expect("thumbnail render should succeed");
    assert_eq!(thumbs.len(), 1);
    assert_eq!(thumbs[0].page_number, 1);
    assert_eq!(thumbs[0].name, "page-1.png");
    assert!(thumbs[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    assert!(thumbs[0].width <= 200 && thumbs[0].height <= 200);
    assert!(thumbs[0].height >= 195); // A4 portrait height hits ~200px cap

    // Crisp 144 DPI render should be ~1190x1684 px.
    let full = render_pages(&marked, &[], &RenderOptions::default())
        .expect("default 144 DPI render should succeed");
    assert_eq!(full.len(), 1);
    assert!(full[0].width >= 1180 && full[0].width <= 1200);
    assert!(full[0].height >= 1680 && full[0].height <= 1690);
}

#[test]
fn renders_redacted_black_bar_and_rejects_invalid_options_or_encrypted_pdf() {
    let base = sample_pdf();
    let redacted = redact(
        &base,
        &[RedactionRegion {
            page: 1,
            rectangle: PdfRect {
                left: 50.0,
                bottom: 680.0,
                right: 400.0,
                top: 760.0,
            },
        }],
    )
    .expect("redact should succeed");

    let rendered = render_pages(
        &redacted,
        &[],
        &RenderOptions {
            dpi: 72.0,
            max_dimension_px: None,
            transparent_background: false,
        },
    )
    .expect("redacted page should render");
    assert!(rendered[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    // Invalid DPI rejected.
    assert!(matches!(
        render_pages(
            &base,
            &[],
            &RenderOptions {
                dpi: 999.0,
                ..RenderOptions::default()
            },
        ),
        Err(Error::RenderFailed { .. })
    ));

    // Encrypted PDF rejected cleanly.
    let encrypted = encrypt_pdf(
        &base,
        &EncryptOptions {
            user_password: "secret".to_owned(),
            ..EncryptOptions::default()
        },
    )
    .expect("encrypt should succeed");
    assert!(matches!(
        render_pages(&encrypted, &[], &RenderOptions::default()),
        Err(Error::EncryptedPdf { input_index: 0 })
    ));
}
