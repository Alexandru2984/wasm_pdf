mod common;

use common::{document_with_pages, normalize_text};
use pdf_engine::{
    Error, MAX_INDEX_PAGES, MAX_INDEX_TEXT_BYTES, PageRange, extract_index_pages, extract_text,
};
use pretty_assertions::assert_eq;

#[test]
fn extracts_all_or_selected_pages_in_document_order() {
    let source = document_with_pages(&["one", "two", "three"]);

    assert_eq!(
        normalize_text(&extract_text(&source, &[]).expect("all text")),
        "one\ntwo\nthree"
    );
    assert_eq!(
        normalize_text(
            &extract_text(&source, &[PageRange { start: 2, end: 3 }]).expect("selected text")
        ),
        "two\nthree"
    );
}

#[test]
fn rejects_invalid_page_ranges() {
    let source = document_with_pages(&["one"]);
    assert_eq!(
        extract_text(&source, &[PageRange { start: 0, end: 1 }]),
        Err(Error::InvalidPageRange {
            start: 0,
            end: 1,
            page_count: 1,
        })
    );
}

#[test]
fn indexing_preserves_original_page_numbers_and_empty_pages() {
    let source = document_with_pages(&["first source", "", "third source"]);
    let pages = extract_index_pages(&source).expect("indexable pages");
    let normalized = pages
        .iter()
        .map(|(number, text)| (*number, normalize_text(text)))
        .collect::<Vec<_>>();
    assert_eq!(
        normalized,
        vec![
            (1, "first source".to_owned()),
            (2, String::new()),
            (3, "third source".to_owned())
        ]
    );
}

#[test]
fn indexing_enforces_page_and_text_limits() {
    let labels = vec!["page"; MAX_INDEX_PAGES + 1];
    assert!(matches!(
        extract_index_pages(&document_with_pages(&labels)),
        Err(Error::TextExtractionFailed { .. })
    ));
    let long = "a".repeat(MAX_INDEX_TEXT_BYTES + 1);
    assert!(matches!(
        extract_index_pages(&document_with_pages(&[&long])),
        Err(Error::TextExtractionFailed { .. })
    ));
}
