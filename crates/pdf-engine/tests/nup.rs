#![allow(clippy::float_cmp)]
#[allow(dead_code)]
mod common;

use lopdf::{Document, Object};
use pdf_engine::{Error, NupOptions, RenderOptions, inspect, nup, render_pages};

#[test]
fn places_vector_pages_in_order_on_sheets_with_inherited_resources() {
    let source = common::document_with_pages(&["One", "Two", "Three"]);
    let mut doc = Document::load_mem(&source).unwrap();
    let pages = doc.get_pages();
    let first = doc.get_dictionary(pages[&1]).unwrap();
    let parent = first.get(b"Parent").unwrap().as_reference().unwrap();
    let resources = first.get(b"Resources").unwrap().clone();
    let tree = doc.get_dictionary_mut(parent).unwrap();
    tree.set("Resources", resources);
    tree.set("Rotate", 90);
    tree.set(
        "CropBox",
        vec![36.into(), 100.into(), 560.into(), 800.into()],
    );
    for page_id in pages.values() {
        let page = doc.get_dictionary_mut(*page_id).unwrap();
        page.remove(b"Resources");
    }
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    let imposed = nup(&bytes, &NupOptions::default()).unwrap();
    let info = inspect(&imposed).unwrap();
    assert_eq!(info.page_count, 2);
    assert_eq!(info.pages[0].width, 842.0);
    assert_eq!(info.pages[0].height, 595.0);
    let output = Document::load_mem(&imposed).unwrap();
    let first_sheet = output.get_pages()[&1];
    let sheet = output.get_dictionary(first_sheet).unwrap();
    let resources = sheet.get(b"Resources").unwrap().as_dict().unwrap();
    let forms = resources.get(b"XObject").unwrap().as_dict().unwrap();
    assert_eq!(forms.len(), 2);
    for (name, label) in [(b"P0", b"One"), (b"P1", b"Two")] {
        let form_id = forms.get(name).unwrap().as_reference().unwrap();
        let form = output.get_object(form_id).unwrap().as_stream().unwrap();
        assert_eq!(
            form.dict.get(b"Subtype").unwrap().as_name().unwrap(),
            b"Form"
        );
        assert!(
            form.get_plain_content()
                .unwrap()
                .windows(label.len())
                .any(|window| window == label)
        );
        assert_eq!(
            form.dict.get(b"BBox").unwrap().as_array().unwrap(),
            &[36.into(), 100.into(), 560.into(), 800.into()]
        );
        let (_, inherited) = output
            .dereference(form.dict.get(b"Resources").unwrap())
            .unwrap();
        assert!(inherited.as_dict().unwrap().has(b"Font"));
    }
    let ops = output
        .get_and_decode_page_content(first_sheet)
        .unwrap()
        .operations;
    let matrices = ops
        .iter()
        .filter(|op| op.operator == "cm")
        .collect::<Vec<_>>();
    assert_eq!(matrices.len(), 2);
    assert_eq!(matrices[0].operands[0].as_float().unwrap(), 0.0);
    assert!(matrices[0].operands[1].as_float().unwrap() < 0.0);
    assert!(matrices[0].operands[2].as_float().unwrap() > 0.0);
    assert!(
        matrices[1].operands[4].as_float().unwrap() > matrices[0].operands[4].as_float().unwrap()
    );
    // Ensure output can also be rendered by the same browser renderer.
    let renders = render_pages(
        &imposed,
        &[],
        &RenderOptions {
            dpi: 72.0,
            ..RenderOptions::default()
        },
    )
    .unwrap();
    assert_eq!(renders.len(), 2);
    assert_eq!(renders[0].width, 842);
    assert_eq!(renders[0].height, 595);
    assert!(renders[0].bytes.starts_with(b"\x89PNG"));
    assert!(matches!(
        sheet.get(b"Contents").unwrap(),
        Object::Reference(_)
    ));
}

#[test]
fn rejects_invalid_layout_options() {
    let source = common::document_with_pages(&["One"]);
    for options in [
        NupOptions {
            columns: 0,
            ..NupOptions::default()
        },
        NupOptions {
            margin: 500.0,
            ..NupOptions::default()
        },
        NupOptions {
            width: f32::NAN,
            ..NupOptions::default()
        },
    ] {
        assert!(matches!(
            nup(&source, &options),
            Err(Error::InvalidNup { .. })
        ));
    }
}
