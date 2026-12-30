#[allow(dead_code)]
mod common;

use pdf_engine::{CompareOptions, Error, WatermarkOptions, compare_pdfs, watermark};

#[test]
fn detects_identical_documents_and_visual_changes() {
    let doc_a = common::document_with_pages(&["Contract versiunea 1", "Anexa A"]);
    let identical = compare_pdfs(&doc_a, &doc_a, &CompareOptions::default())
        .expect("identical comparison should succeed");
    assert!(identical.report.all_identical);
    assert_eq!(identical.report.page_count_a, 2);
    assert_eq!(identical.report.page_count_b, 2);
    assert_eq!(identical.report.identical_pages, 2);
    assert_eq!(identical.report.changed_pages, 0);
    assert!((identical.report.overall_diff_percent - 0.0).abs() < f64::EPSILON);
    assert_eq!(identical.diff_images.len(), 2);
    assert!(
        identical.diff_images[0]
            .bytes
            .starts_with(b"\x89PNG\r\n\x1a\n")
    );

    // Modify page 1 via watermark while leaving page 2 untouched.
    let doc_b = watermark(
        &doc_a,
        &[pdf_engine::PageRange { start: 1, end: 1 }],
        &WatermarkOptions {
            text: "REVIZUIT".to_owned(),
            x: 72.0,
            y: 420.0,
            font_size: 48.0,
            rotation_degrees: 0.0,
            opacity: 0.9,
        },
    )
    .expect("watermark should succeed");

    let diff = compare_pdfs(&doc_a, &doc_b, &CompareOptions::default())
        .expect("modified comparison should succeed");
    assert!(!diff.report.all_identical);
    assert_eq!(diff.report.identical_pages, 1);
    assert_eq!(diff.report.changed_pages, 1);
    assert!(!diff.report.pages[0].identical);
    assert!(diff.report.pages[0].changed_pixels > 100);
    assert!(diff.report.pages[0].diff_percent > 0.0);
    assert!(diff.report.pages[1].identical);
}

#[test]
fn handles_different_page_counts_and_rejects_invalid_options() {
    let one_page = common::document_with_pages(&["Pagina 1"]);
    let two_pages = common::document_with_pages(&["Pagina 1", "Pagina 2 extra"]);

    let diff = compare_pdfs(
        &one_page,
        &two_pages,
        &CompareOptions {
            dpi: 72.0,
            threshold: 8,
        },
    )
    .expect("different page count comparison should succeed");
    assert_eq!(diff.report.page_count_a, 1);
    assert_eq!(diff.report.page_count_b, 2);
    assert_eq!(diff.report.compared_pages, 2);
    assert!(diff.report.pages[0].identical);
    assert!(!diff.report.pages[1].present_in_first);
    assert!(diff.report.pages[1].present_in_second);
    assert!(!diff.report.pages[1].identical);
    assert!((diff.report.pages[1].diff_percent - 100.0).abs() < 0.01);

    let bad_dpi = compare_pdfs(
        &one_page,
        &one_page,
        &CompareOptions {
            dpi: 500.0,
            threshold: 8,
        },
    )
    .expect_err("DPI > 200 should fail");
    assert_eq!(bad_dpi.code(), "compare_failed");
    assert!(matches!(bad_dpi, Error::CompareFailed { .. }));
}

#[test]
fn preserves_physical_scale_and_rejects_restricted_documents() {
    use lopdf::Document;
    use pdf_engine::{EncryptOptions, encrypt_pdf};

    let original = common::document_with_pages(&["Same text"]);
    let mut larger = Document::load_mem(&original).unwrap();
    let page_id = larger.get_pages()[&1];
    larger.get_dictionary_mut(page_id).unwrap().set(
        "MediaBox",
        vec![0.into(), 0.into(), 1190.into(), 1684.into()],
    );
    let mut bytes = Vec::new();
    larger.save_to(&mut bytes).unwrap();
    let result = compare_pdfs(
        &original,
        &bytes,
        &CompareOptions {
            dpi: 200.0,
            threshold: 8,
        },
    )
    .unwrap();
    assert!(!result.report.all_identical);
    assert!(result.report.pages[0].dimensions_changed);
    assert!(result.report.pages[0].changed_pixels > 0);
    assert!(result.report.pages[0].width <= 1600 && result.report.pages[0].height <= 1600);
    let restricted = encrypt_pdf(
        &original,
        &EncryptOptions {
            owner_password: "owner".to_owned(),
            ..EncryptOptions::default()
        },
    )
    .unwrap();
    assert!(matches!(
        compare_pdfs(&original, &restricted, &CompareOptions::default()),
        Err(Error::EncryptedPdf { input_index: 1 })
    ));
}
