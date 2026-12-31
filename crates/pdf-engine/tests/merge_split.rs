mod common;

use common::{document_with_pages, normalize_text};
use lopdf::xref::XrefType;
use lopdf::{Document, Object, Stream, dictionary};
use pdf_engine::{Error, PageRange, merge, split};
use pretty_assertions::assert_eq;

#[test]
fn merges_documents_in_input_order() {
    let first = document_with_pages(&["first", "second"]);
    let second = document_with_pages(&["third"]);

    let bytes = merge(&[first, second]).expect("documents should merge");
    let merged = Document::load_mem(&bytes).expect("merged bytes should be a PDF");

    assert_eq!(merged.get_pages().len(), 3);
    assert_eq!(
        normalize_text(&merged.extract_text(&[1, 2, 3]).expect("text extraction")),
        "first\nsecond\nthird"
    );
}

// Some producers allocate the catalogue before page objects, leaving the
// final page with the highest object ID in the source PDF.
fn catalogue_first_pdf(labels: &[&str]) -> Vec<u8> {
    let mut document = Document::with_version("1.4");
    document.reference_table.cross_reference_type = XrefType::CrossReferenceTable;
    let catalog_id = document.new_object_id();
    let pages_id = document.new_object_id();
    let font_id = document.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let mut kids = Vec::new();
    for label in labels {
        let stream_id = document.add_object(Stream::new(
            dictionary! {},
            format!("BT /F1 24 Tf 72 720 Td ({label}) Tj ET").into_bytes(),
        ));
        let page_id = document.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => stream_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        });
        kids.push(Object::Reference(page_id));
    }
    document.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids,
            "Count" => u32::try_from(labels.len()).expect("page count fits"),
        }),
    );
    document.objects.insert(
        catalog_id,
        Object::Dictionary(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id,
        }),
    );
    document.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).expect("test PDF should save");
    bytes
}

#[test]
fn merge_reserves_page_ids_before_allocating_the_new_page_tree() {
    let source = catalogue_first_pdf(&["first", "second"]);
    let other = catalogue_first_pdf(&["third"]);
    let merged = Document::load_mem(&merge(&[source, other]).expect("merge should succeed"))
        .expect("merged PDF should load");
    let tree_id = merged
        .catalog()
        .unwrap()
        .get(b"Pages")
        .unwrap()
        .as_reference()
        .unwrap();
    let kids = merged
        .get_dictionary(tree_id)
        .unwrap()
        .get(b"Kids")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(kids.len(), 3);
    for kid in kids {
        let page_id = kid.as_reference().unwrap();
        assert_ne!(page_id, tree_id);
        assert_eq!(
            merged
                .get_dictionary(page_id)
                .unwrap()
                .get(b"Type")
                .unwrap()
                .as_name()
                .unwrap(),
            b"Page"
        );
    }
    assert_eq!(merged.get_pages().len(), 3);
    assert_eq!(
        normalize_text(&merged.extract_text(&[1, 2, 3]).unwrap()),
        "first\nsecond\nthird"
    );
}

#[test]
fn splits_inclusive_ranges_and_preserves_request_order() {
    let source = document_with_pages(&["one", "two", "three", "four"]);
    let outputs = split(
        &source,
        &[
            PageRange { start: 3, end: 4 },
            PageRange { start: 1, end: 1 },
        ],
    )
    .expect("document should split");

    assert_eq!(outputs.len(), 2);
    let last_two = Document::load_mem(&outputs[0]).expect("first output should be a PDF");
    let first = Document::load_mem(&outputs[1]).expect("second output should be a PDF");
    assert_eq!(last_two.get_pages().len(), 2);
    assert_eq!(first.get_pages().len(), 1);
    assert_eq!(
        normalize_text(&last_two.extract_text(&[1, 2]).expect("text extraction")),
        "three\nfour"
    );
    assert_eq!(
        normalize_text(&first.extract_text(&[1]).expect("text extraction")),
        "one"
    );
}

#[test]
fn rejects_invalid_ranges() {
    let source = document_with_pages(&["one", "two"]);

    assert_eq!(
        split(&source, &[PageRange { start: 0, end: 1 }]),
        Err(Error::InvalidPageRange {
            start: 0,
            end: 1,
            page_count: 2,
        })
    );
    assert_eq!(
        split(&source, &[PageRange { start: 2, end: 1 }]),
        Err(Error::InvalidPageRange {
            start: 2,
            end: 1,
            page_count: 2,
        })
    );
}

#[test]
fn merges_reordered_documents_preserving_logical_page_order() {
    let first = document_with_pages(&["one", "two", "three", "four"]);
    let reordered = pdf_engine::reorder(&first, &[4, 2, 1, 3]).expect("document should reorder");
    let second = document_with_pages(&["five"]);

    let merged_bytes = merge(&[reordered, second]).expect("reordered document should merge");
    let merged = Document::load_mem(&merged_bytes).expect("merged bytes should be a PDF");

    assert_eq!(merged.get_pages().len(), 5);
    assert_eq!(
        normalize_text(
            &merged
                .extract_text(&[1, 2, 3, 4, 5])
                .expect("text extraction")
        ),
        "four\ntwo\none\nthree\nfive"
    );
}

#[test]
fn rejects_missing_and_malformed_inputs() {
    assert_eq!(merge(&[]), Err(Error::NoDocuments));
    assert!(matches!(
        merge(&[b"not a PDF".to_vec()]),
        Err(Error::InvalidPdf { input_index: 0, .. })
    ));
}
