use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use pdf_engine::{
    AnnotationItem, Error, PdfRect, RenderOptions, annotate, extract_text, render_pages,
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
            Operation::new("Tf", vec!["F1".into(), 14.into()]),
            Operation::new("Td", vec![72.into(), 720.into()]),
            Operation::new("Tj", vec![Object::string_literal("Document original")]),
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
fn applies_unicode_text_highlight_rectangle_and_freehand_annotations() {
    let base = sample_pdf();
    let annotated = annotate(
        &base,
        &[
            AnnotationItem::Highlight {
                page: 1,
                rectangle: PdfRect {
                    left: 68.0,
                    bottom: 714.0,
                    right: 220.0,
                    top: 738.0,
                },
                color: [1.0, 0.94, 0.25],
                opacity: 0.45,
            },
            AnnotationItem::Text {
                page: 1,
                x: 72.0,
                y: 660.0,
                text: "Notă: verificat de Ștefan!".to_owned(),
                font_size: 16.0,
                color: [0.1, 0.25, 0.7],
                opacity: 1.0,
            },
            AnnotationItem::Rectangle {
                page: 1,
                rectangle: PdfRect {
                    left: 60.0,
                    bottom: 640.0,
                    right: 360.0,
                    top: 690.0,
                },
                stroke_color: [0.85, 0.12, 0.12],
                fill_color: None,
                line_width: 2.0,
                opacity: 0.9,
            },
            AnnotationItem::Freehand {
                page: 1,
                points: vec![
                    [80.0, 520.0],
                    [115.0, 545.0],
                    [160.0, 515.0],
                    [210.0, 540.0],
                ],
                stroke_color: [0.05, 0.05, 0.05],
                line_width: 2.5,
                opacity: 1.0,
            },
        ],
    )
    .expect("annotate should succeed");

    let text = extract_text(&annotated, &[]).expect("extract text");
    assert!(text.contains("Document original"));
    assert!(text.contains("Notă: verificat de Ștefan!"));

    // Verify hayro renders the annotated PDF cleanly.
    let pngs = render_pages(&annotated, &[], &RenderOptions::default()).expect("render annotated");
    assert_eq!(pngs.len(), 1);
    assert!(pngs[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));
}

#[test]
fn rejects_invalid_annotations() {
    let base = sample_pdf();
    assert!(matches!(
        annotate(&base, &[]),
        Err(Error::InvalidAnnotation { .. })
    ));
    assert!(matches!(
        annotate(
            &base,
            &[AnnotationItem::Freehand {
                page: 1,
                points: vec![[10.0, 10.0]],
                stroke_color: [0.0, 0.0, 0.0],
                line_width: 2.0,
                opacity: 1.0,
            }]
        ),
        Err(Error::InvalidAnnotation { .. })
    ));
    assert!(matches!(
        annotate(
            &base,
            &[AnnotationItem::Text {
                page: 5,
                x: 10.0,
                y: 10.0,
                text: "Out of bounds".to_owned(),
                font_size: 12.0,
                color: [0.0, 0.0, 0.0],
                opacity: 1.0,
            }]
        ),
        Err(Error::InvalidPageRange { .. })
    ));
}
