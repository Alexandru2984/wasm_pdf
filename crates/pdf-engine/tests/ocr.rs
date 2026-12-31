#[allow(dead_code)]
mod common;

use lopdf::{Document, Object, Stream, dictionary};
use pdf_engine::{
    Error, OcrLayerStatus, OcrLine, OcrOptions, OcrPage, PageRange, RenderOptions, extract_text,
    finish_ocr, prepare_ocr_pages, render_pages,
};

fn scanned_fixture() -> Vec<u8> {
    let source = common::document_with_pages(&["First", "Already searchable", "Third"]);
    let mut doc = Document::load_mem(&source).unwrap();
    let pages = doc.get_pages();
    for number in [1, 3] {
        let id = doc.add_object(Stream::new(
            dictionary! {},
            b"0.3 g 50 600 200 30 re f".to_vec(),
        ));
        doc.get_dictionary_mut(pages[&number])
            .unwrap()
            .set("Contents", id);
    }
    // A rotated, cropped page ensures the raster geometry is mapped back to
    // the original page coordinate system.
    let third = doc.get_dictionary_mut(pages[&3]).unwrap();
    third.set(
        "CropBox",
        vec![36.into(), 100.into(), 560.into(), 800.into()],
    );
    third.set("Rotate", 90);
    let mut bytes = vec![];
    doc.save_to(&mut bytes).unwrap();
    bytes
}

fn recognized_page(number: u32, text: &str, width: u32, height: u32) -> OcrPage {
    OcrPage {
        page_number: number,
        width,
        height,
        confidence: 96.0,
        text: text.to_owned(),
        lines: vec![OcrLine {
            text: text.to_owned(),
            x0: 20,
            y0: 40,
            x1: 300,
            y1: 80,
        }],
    }
}

#[test]
fn adds_invisible_unicode_text_to_scanned_pages_preserving_source_geometry() {
    let source = scanned_fixture();
    let options = OcrOptions::default();
    let renders = prepare_ocr_pages(&source, &[], &options).unwrap();
    assert_eq!(renders.len(), 3);
    assert!(
        renders
            .iter()
            .all(|page| page.width <= 2400 && page.height <= 2400)
    );
    let recognized = renders
        .iter()
        .zip(["România şi ţară", "Duplicate text", "Anexa șase"])
        .map(|(page, text)| recognized_page(page.page_number, text, page.width, page.height))
        .collect();
    let result = finish_ocr(&source, &[], &options, recognized).unwrap();
    assert!(result.text.contains("România și țară"));
    assert_eq!(result.report.pages[0].layer, OcrLayerStatus::Added);
    assert_eq!(result.report.pages[1].layer, OcrLayerStatus::ExistingText);
    assert_eq!(result.report.pages[2].layer, OcrLayerStatus::Added);
    let output = result.pdf.unwrap();
    let extracted = extract_text(&output, &[]).unwrap();
    assert!(extracted.contains("România și țară"), "{extracted}");
    assert!(extracted.contains("Anexa șase"), "{extracted}");
    assert!(extracted.contains("Already searchable"), "{extracted}");
    assert!(!extracted.contains("Duplicate text"), "{extracted}");
    let doc = Document::load_mem(&output).unwrap();
    let pages = doc.get_pages();
    assert_eq!(pages.len(), 3);
    let ops = doc.get_and_decode_page_content(pages[&3]).unwrap();
    assert!(
        ops.operations
            .iter()
            .any(|op| op.operator == "Tr" && op.operands == vec![Object::Integer(3)])
    );
    let matrix = ops
        .operations
        .iter()
        .find(|op| op.operator == "Tm")
        .unwrap();
    assert!(matrix.operands[1].as_float().unwrap() > 0.0);
    assert!(matrix.operands[2].as_float().unwrap() < 0.0);

    // Invisible overlay must leave every rendered page pixel-identical.
    let render_options = RenderOptions {
        dpi: 72.0,
        ..RenderOptions::default()
    };
    let before = render_pages(&source, &[], &render_options).unwrap();
    let after = render_pages(&output, &[], &render_options).unwrap();
    for (before, after) in before.iter().zip(after) {
        assert_eq!(before.bytes, after.bytes);
    }
}

#[test]
fn validates_ocr_limits_and_does_not_change_text_only_inputs() {
    let source = scanned_fixture();
    let range = [PageRange { start: 1, end: 1 }];
    let options = OcrOptions {
        searchable_pdf: false,
        ..OcrOptions::default()
    };
    let recognized = vec![recognized_page(1, "Text", 600, 800)];
    let result = finish_ocr(&source, &range, &options, recognized.clone()).unwrap();
    assert!(result.pdf.is_none());
    assert_eq!(result.report.pages[0].layer, OcrLayerStatus::TextOnly);
    let mut invalid = recognized.clone();
    invalid[0].lines[0].x1 = 601;
    assert!(matches!(
        finish_ocr(&source, &range, &options, invalid),
        Err(Error::OcrFailed { .. })
    ));
    assert!(matches!(
        finish_ocr(&source, &[], &options, recognized),
        Err(Error::OcrFailed { .. })
    ));
    let large = common::document_with_pages(&["Page"; 13]);
    assert!(matches!(
        prepare_ocr_pages(&large, &[], &OcrOptions::default()),
        Err(Error::OcrFailed { .. })
    ));
}
