mod common;

use common::{document_with_pages, normalize_text};
use lopdf::{Document, Object, Stream, dictionary};
use pdf_engine::{
    CompressOptions, Error, PageRange, PdfRect, compress, crop, delete_pages, inspect, merge,
    rotate,
};
use pretty_assertions::assert_eq;

#[test]
fn compresses_streams_and_optionally_strips_metadata() {
    let repeated = "PDF local WASM optimization payload ".repeat(200);
    let base = document_with_pages(&[&repeated, &repeated]);
    let mut document = Document::load_mem(&base).expect("base PDF");
    let info_id = document.add_object(dictionary! {
        "Title" => Object::string_literal("Confidential Report"),
        "Author" => Object::string_literal("Alice"),
        "Producer" => Object::string_literal("Test Suite"),
    });
    document.trailer.set("Info", info_id);
    let xmp_id = document.add_object(Stream::new(
        dictionary! {
            "Type" => "Metadata",
            "Subtype" => "XML",
        },
        b"<x:xmpmeta>metadata</x:xmpmeta>".to_vec(),
    ));
    document
        .catalog_mut()
        .expect("catalog")
        .set("Metadata", xmp_id);
    let mut source = Vec::new();
    document.save_to(&mut source).expect("metadata PDF");

    let kept = compress(
        &source,
        &CompressOptions {
            strip_metadata: false,
        },
    )
    .expect("compression without stripping should succeed");
    assert!(
        kept.len() < source.len(),
        "compressed PDF ({}) should be smaller than uncompressed source ({})",
        kept.len(),
        source.len()
    );
    let kept_info = inspect(&kept).expect("compressed PDF should inspect");
    assert_eq!(
        kept_info.metadata.title.as_deref(),
        Some("Confidential Report")
    );
    assert_eq!(kept_info.metadata.author.as_deref(), Some("Alice"));

    let stripped = compress(
        &source,
        &CompressOptions {
            strip_metadata: true,
        },
    )
    .expect("compression with stripping should succeed");
    let stripped_doc = Document::load_mem(&stripped).expect("stripped PDF");
    assert!(stripped_doc.trailer.get(b"Info").is_err());
    assert!(
        stripped_doc
            .catalog()
            .expect("catalog")
            .get(b"Metadata")
            .is_err()
    );
    let stripped_info = inspect(&stripped).expect("stripped PDF should inspect");
    assert_eq!(stripped_info.page_count, 2);
    assert_eq!(stripped_info.metadata.title, None);
    assert_eq!(stripped_info.metadata.author, None);
    assert!(
        normalize_text(&stripped_doc.extract_text(&[1]).expect("text"))
            .contains("PDF local WASM optimization payload")
    );
}

#[test]
fn deletes_selected_pages_and_rejects_deleting_all_pages() {
    let source = document_with_pages(&["one", "two", "three", "four", "five"]);
    let trimmed = delete_pages(
        &source,
        &[
            PageRange { start: 2, end: 3 },
            PageRange { start: 5, end: 5 },
        ],
    )
    .expect("selected pages should delete");
    let output = Document::load_mem(&trimmed).expect("trimmed PDF");

    assert_eq!(output.get_pages().len(), 2);
    assert_eq!(
        normalize_text(&output.extract_text(&[1, 2]).expect("remaining text")),
        "one\nfour"
    );

    assert_eq!(delete_pages(&source, &[]), Err(Error::NoPageRanges));
    assert_eq!(
        delete_pages(&source, &[PageRange { start: 1, end: 5 }]),
        Err(Error::CannotDeleteAllPages)
    );
    assert_eq!(
        delete_pages(&source, &[PageRange { start: 1, end: 6 }]),
        Err(Error::InvalidPageRange {
            start: 1,
            end: 6,
            page_count: 5,
        })
    );
}

#[test]
fn inspects_page_geometry_rotation_crop_and_utf16_metadata() {
    let base = document_with_pages(&["first", "second"]);
    let rotated = rotate(&base, &[PageRange { start: 2, end: 2 }], 90).expect("rotate");
    let cropped = crop(
        &rotated,
        &[PageRange { start: 1, end: 1 }],
        PdfRect {
            left: 10.0,
            bottom: 20.0,
            right: 410.0,
            top: 620.0,
        },
    )
    .expect("crop");
    let mut document = Document::load_mem(&cropped).expect("cropped PDF");
    // UTF-16BE BOM + "Raport"
    let mut utf16_title = vec![0xFE, 0xFF];
    for unit in "Raport PDF".encode_utf16() {
        utf16_title.extend_from_slice(&unit.to_be_bytes());
    }
    let info_id = document.add_object(dictionary! {
        "Title" => Object::string_literal(utf16_title),
        "Creator" => Object::string_literal("WASM Editor"),
    });
    document.trailer.set("Info", info_id);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).expect("save inspected PDF");

    let info = inspect(&bytes).expect("inspect should succeed");
    assert_eq!(info.page_count, 2);
    assert_eq!(info.file_size_bytes, bytes.len());
    assert!(!info.has_acroform);
    assert_eq!(info.widget_count, 0);
    assert_eq!(info.metadata.title.as_deref(), Some("Raport PDF"));
    assert_eq!(info.metadata.creator.as_deref(), Some("WASM Editor"));

    // Page 1 is cropped to 400 x 600 with 0 rotation.
    assert_eq!(info.pages[0].number, 1);
    assert!((info.pages[0].width - 400.0).abs() < 0.01);
    assert!((info.pages[0].height - 600.0).abs() < 0.01);
    assert_eq!(info.pages[0].rotation, 0);
    assert!(info.pages[0].crop_box.is_some());

    // Page 2 is rotated 90 degrees, so 595 x 842 becomes 842 x 595.
    assert_eq!(info.pages[1].number, 2);
    assert!((info.pages[1].width - 842.0).abs() < 0.01);
    assert!((info.pages[1].height - 595.0).abs() < 0.01);
    assert_eq!(info.pages[1].rotation, 90);
}

#[test]
fn handles_hundred_page_document_pipeline_cleanly() {
    let labels = (1..=100)
        .map(|index| format!("Page {index} {}", "content ".repeat(20)))
        .collect::<Vec<_>>();
    let refs = labels.iter().map(String::as_str).collect::<Vec<_>>();
    let large = document_with_pages(&refs);

    let info = inspect(&large).expect("100-page PDF should inspect");
    assert_eq!(info.page_count, 100);

    let compressed = compress(
        &large,
        &CompressOptions {
            strip_metadata: true,
        },
    )
    .expect("100-page PDF should compress");
    assert!(compressed.len() < large.len());

    // Tiny streams should not bloat when compressed.
    let tiny = document_with_pages(&["a", "b"]);
    let tiny_compressed = compress(&tiny, &CompressOptions::default()).expect("tiny compress");
    assert!(tiny_compressed.len() <= tiny.len() + 32);

    let merged = merge(&[compressed.clone(), compressed]).expect("200-page merge should succeed");
    assert_eq!(inspect(&merged).expect("merged inspect").page_count, 200);
}
