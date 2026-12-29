use std::collections::BTreeMap;

use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use pdf_engine::{
    Error, FormFieldType, FormFillOptions, RenderOptions, fill_form, inspect, inspect_form_fields,
    render_pages,
};

fn sample_acroform_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let tree_id = doc.new_object_id();
    let page_id = doc.new_object_id();

    let name_field = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("full_name"),
        "TU" => Object::string_literal("Nume complet"),
        "V" => Object::string_literal(""),
        "Rect" => vec![72.0_f32.into(), 700.0_f32.into(), 320.0_f32.into(), 724.0_f32.into()],
        "P" => page_id,
    });

    let agree_field = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Btn",
        "T" => Object::string_literal("agree_terms"),
        "TU" => Object::string_literal("Accept termenii"),
        "V" => "Off",
        "AS" => "Off",
        "Rect" => vec![72.0_f32.into(), 660.0_f32.into(), 90.0_f32.into(), 678.0_f32.into()],
        "P" => page_id,
    });

    let city_field = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Ch",
        "T" => Object::string_literal("city"),
        "Opt" => vec![
            Object::string_literal("Bucuresti"),
            Object::string_literal("Cluj-Napoca"),
            Object::string_literal("Iasi"),
        ],
        "Rect" => vec![72.0_f32.into(), 615.0_f32.into(), 260.0_f32.into(), 638.0_f32.into()],
        "P" => page_id,
    });

    let content_id = doc.add_object(Stream::new(Dictionary::new(), Vec::new()));
    doc.objects.insert(
        page_id,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => tree_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Contents" => content_id,
            "Annots" => vec![name_field.into(), agree_field.into(), city_field.into()],
        }),
    );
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
        "AcroForm" => dictionary! {
            "Fields" => vec![name_field.into(), agree_field.into(), city_field.into()],
            "NeedAppearances" => true,
        },
    });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn inspects_and_fills_text_checkbox_and_choice_fields_with_unicode_and_flatten() {
    let form_pdf = sample_acroform_pdf();
    let fields = inspect_form_fields(&form_pdf).expect("inspect form fields");
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[0].name, "full_name");
    assert_eq!(fields[0].field_type, FormFieldType::Text);
    assert_eq!(fields[0].tooltip.as_deref(), Some("Nume complet"));
    assert_eq!(fields[0].page_number, Some(1));
    assert_eq!(fields[1].field_type, FormFieldType::Checkbox);
    assert_eq!(fields[1].value, "false");
    assert_eq!(fields[2].field_type, FormFieldType::Choice);
    assert_eq!(fields[2].options, vec!["Bucuresti", "Cluj-Napoca", "Iasi"]);

    let mut values = BTreeMap::new();
    values.insert("full_name".to_owned(), "Ștefan Mărginean".to_owned());
    values.insert("agree_terms".to_owned(), "true".to_owned());
    values.insert("city".to_owned(), "Cluj-Napoca".to_owned());

    // 1. Fill without flattening -> fields remain editable with updated values & appearances.
    let filled = fill_form(
        &form_pdf,
        &FormFillOptions {
            values: values.clone(),
            flatten: false,
        },
    )
    .expect("fill_form should succeed");

    let updated_fields = inspect_form_fields(&filled).expect("re-inspect filled form");
    assert_eq!(updated_fields[0].value, "Ștefan Mărginean");
    assert_eq!(updated_fields[1].value, "true");
    assert_eq!(updated_fields[2].value, "Cluj-Napoca");

    // Filled PDF renders cleanly via hayro.
    let rendered = render_pages(&filled, &[], &RenderOptions::default()).expect("render filled");
    assert!(rendered[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    // 2. Fill with flatten = true -> AcroForm removed & Romanian text baked into page content!
    let flattened = fill_form(
        &form_pdf,
        &FormFillOptions {
            values,
            flatten: true,
        },
    )
    .expect("fill_form with flatten should succeed");

    let flat_info = inspect(&flattened).expect("inspect flattened");
    assert!(!flat_info.has_acroform);
    assert_eq!(flat_info.widget_count, 0);

    // Flattened appearances are embedded Form XObjects and render cleanly via hayro.
    let flat_pngs =
        render_pages(&flattened, &[], &RenderOptions::default()).expect("render flattened");
    assert!(flat_pngs[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    let flat_doc = Document::load_mem(&flattened).expect("load flattened");
    let form_xobject_count = flat_doc
        .objects
        .values()
        .filter(|obj| {
            obj.as_stream()
                .ok()
                .and_then(|s| s.dict.get(b"Subtype").ok())
                .and_then(|v| v.as_name().ok())
                == Some(b"Form")
        })
        .count();
    assert_eq!(form_xobject_count, 3);
    assert!(
        flattened
            .windows(b"Cluj-Napoca".len())
            .any(|w| w == b"Cluj-Napoca")
    );
}

#[test]
fn rejects_filling_when_no_matching_fields_exist() {
    let form_pdf = sample_acroform_pdf();
    let mut values = BTreeMap::new();
    values.insert("unknown_field".to_owned(), "value".to_owned());
    assert!(matches!(
        fill_form(
            &form_pdf,
            &FormFillOptions {
                values,
                flatten: false,
            },
        ),
        Err(Error::FormError { .. })
    ));
}
