#[allow(dead_code)]
mod common;

use lopdf::{Document, Object, ObjectId, decode_text_string};
use pdf_engine::{BookmarkEntry, Error, set_bookmarks};

fn entry(title: &str, page: u32, depth: u8) -> BookmarkEntry {
    BookmarkEntry {
        title: title.to_owned(),
        page,
        depth,
    }
}

fn reference(doc: &Document, id: ObjectId, key: &[u8]) -> ObjectId {
    doc.get_dictionary(id)
        .unwrap()
        .get(key)
        .unwrap()
        .as_reference()
        .unwrap()
}

#[test]
fn creates_and_replaces_unicode_hierarchical_outlines() {
    let source = common::document_with_pages(&["Page one", "Page two", "Page three"]);
    let result = set_bookmarks(
        &source,
        &[
            entry("Capitolul întâi", 1, 0),
            entry("Secțiunea științifică", 2, 1),
            entry("Detalii", 3, 2),
            entry("Anexe", 3, 0),
        ],
    )
    .unwrap();
    let doc = Document::load_mem(&result).unwrap();
    let root = doc
        .catalog()
        .unwrap()
        .get(b"Outlines")
        .unwrap()
        .as_reference()
        .unwrap();
    let first = reference(&doc, root, b"First");
    let last = reference(&doc, root, b"Last");
    let child = reference(&doc, first, b"First");
    let grandchild = reference(&doc, child, b"First");
    assert_eq!(
        doc.get_dictionary(root)
            .unwrap()
            .get(b"Count")
            .unwrap()
            .as_i64()
            .unwrap(),
        4
    );
    assert_eq!(reference(&doc, first, b"Next"), last);
    assert_eq!(reference(&doc, last, b"Prev"), first);
    assert_eq!(reference(&doc, child, b"Parent"), first);
    assert_eq!(reference(&doc, grandchild, b"Parent"), child);
    let child_dict = doc.get_dictionary(child).unwrap();
    assert_eq!(
        decode_text_string(child_dict.get(b"Title").unwrap()).unwrap(),
        "Secțiunea științifică"
    );
    let dest = child_dict.get(b"Dest").unwrap().as_array().unwrap();
    assert_eq!(dest[0], Object::Reference(doc.get_pages()[&2]));
    assert_eq!(dest[1].as_name().unwrap(), b"Fit");
    let replaced = set_bookmarks(&result, &[entry("Replacement", 2, 0)]).unwrap();
    let replaced_doc = Document::load_mem(&replaced).unwrap();
    let root = replaced_doc
        .catalog()
        .unwrap()
        .get(b"Outlines")
        .unwrap()
        .as_reference()
        .unwrap();
    assert_eq!(
        replaced_doc
            .get_dictionary(root)
            .unwrap()
            .get(b"Count")
            .unwrap()
            .as_i64()
            .unwrap(),
        1
    );
    let cleared = set_bookmarks(&replaced, &[]).unwrap();
    let cleared_doc = Document::load_mem(&cleared).unwrap();
    assert!(!cleared_doc.catalog().unwrap().has(b"Outlines"));
    assert_eq!(cleared_doc.get_pages().len(), 3);
    assert_eq!(
        pdf_engine::extract_text(&source, &[]).unwrap(),
        pdf_engine::extract_text(&cleared, &[]).unwrap()
    );
}

#[test]
fn rejects_invalid_destinations_and_hierarchy() {
    let source = common::document_with_pages(&["One"]);
    for entries in [
        vec![entry("Missing", 2, 0)],
        vec![entry("Child first", 1, 1)],
        vec![entry("Parent", 1, 0), entry("Skipped level", 1, 2)],
        vec![entry("  ", 1, 0)],
    ] {
        assert!(matches!(
            set_bookmarks(&source, &entries),
            Err(Error::InvalidBookmark { .. })
        ));
    }
}
