use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use pdf_engine::{
    EncryptOptions, Error, PdfAConvertOptions, RenderOptions, convert_to_pdfa2b, encrypt_pdf,
    extract_text, render_pages, validate_pdfa2b,
};

fn non_compliant_pdf_with_js_and_base14(font_name: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.4");
    doc.binary_mark.clear();
    let tree_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => font_name,
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let content = Content {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 16.into()]),
            Operation::new("Td", vec![72.into(), 720.into()]),
            Operation::new(
                "Tj",
                vec![Object::string_literal("Archive ISO 19005-2 Test")],
            ),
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
        "AA" => dictionary! { "O" => dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("app.alert(1);") } },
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
        "OpenAction" => dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("app.alert(2);") },
    });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn converts_base14_pdf_with_js_into_valid_pdfa2b_and_renders_cleanly() {
    let raw = non_compliant_pdf_with_js_and_base14("Helvetica");

    // Before conversion: fails validation on multiple checks.
    let before = validate_pdfa2b(&raw).expect("validate before");
    assert!(!before.compliant);
    assert!(before.unembedded_fonts.iter().any(|f| f == "Helvetica"));

    // Convert to PDF/A-2b with Romanian title & author.
    let converted = convert_to_pdfa2b(
        &raw,
        &PdfAConvertOptions {
            title: Some("Arhivă Ștefan 2026".to_owned()),
            author: Some("Alexandru Mărginean".to_owned()),
            timestamp_unix: Some(1_767_000_000),
        },
    )
    .expect("PDF/A-2b conversion should succeed");

    assert!(converted.report.compliant, "report: {:?}", converted.report);
    assert!(converted.report.unembedded_fonts.is_empty());
    assert!(converted.report.checks.iter().all(|c| c.passed));

    // Independent re-validation passes 100%.
    let after = validate_pdfa2b(&converted.pdf).expect("validate after");
    assert!(after.compliant);
    assert!(after.checks.iter().all(|c| c.passed));

    // Content text stays extractable and renders cleanly via hayro.
    let text = extract_text(&converted.pdf, &[]).expect("extract text");
    assert!(text.contains("Archive ISO 19005-2 Test"));
    let pngs = render_pages(&converted.pdf, &[], &RenderOptions::default()).expect("render pdfa");
    assert!(pngs[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));
}

#[test]
fn honestly_flags_unknown_unembedded_fonts_and_rejects_encrypted_pdfs() {
    let unknown_font_pdf = non_compliant_pdf_with_js_and_base14("CustomCorporateFont-Regular");
    let converted =
        convert_to_pdfa2b(&unknown_font_pdf, &PdfAConvertOptions::default()).expect("convert");
    assert!(!converted.report.compliant);
    assert_eq!(
        converted.report.unembedded_fonts,
        vec!["CustomCorporateFont-Regular"]
    );

    let plain = non_compliant_pdf_with_js_and_base14("Helvetica");
    let encrypted = encrypt_pdf(
        &plain,
        &EncryptOptions {
            user_password: "secret".to_owned(),
            ..EncryptOptions::default()
        },
    )
    .expect("encrypt");
    assert!(matches!(
        convert_to_pdfa2b(&encrypted, &PdfAConvertOptions::default()),
        Err(Error::EncryptedPdf { input_index: 0 })
    ));
}
