mod common;

use std::io::Write;

use common::{document_with_pages, normalize_text};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use lopdf::{Document, Object, Stream, dictionary};
use pdf_engine::{
    Error, ImagePageSize, ImagesToPdfOptions, MetadataUpdate, PageNumberOptions,
    PageNumberPosition, PageRange, images_to_pdf, inspect, page_numbers, update_metadata,
};
use pretty_assertions::assert_eq;

/// Minimal valid JPEG bitstream containing SOI, SOF0 (800x400 RGB), SOS, EOI.
fn sample_jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8];
    // SOF0 marker: length 17 (8 + 3*3), precision 8, height, width, 3 components
    bytes.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&[3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
    // SOS + EOI
    bytes.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
    bytes.extend_from_slice(&[0xFF, 0xD9]);
    bytes
}

fn png_chunk(tag: [u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 12);
    out.extend_from_slice(&(u32::try_from(data.len()).expect("len")).to_be_bytes());
    out.extend_from_slice(&tag);
    out.extend_from_slice(data);
    // Stub CRC (our decoder validates structure & zlib integrity)
    out.extend_from_slice(&[0, 0, 0, 0]);
    out
}

fn build_png(
    width: u32,
    height: u32,
    color_type: u8,
    palette: Option<&[u8]>,
    trns: Option<&[u8]>,
    scanlines: &[u8],
) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, color_type, 0, 0, 0]);
    out.extend_from_slice(&png_chunk(*b"IHDR", &ihdr));
    if let Some(plte) = palette {
        out.extend_from_slice(&png_chunk(*b"PLTE", plte));
    }
    if let Some(alpha) = trns {
        out.extend_from_slice(&png_chunk(*b"tRNS", alpha));
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(scanlines).expect("zlib write");
    let compressed = encoder.finish().expect("zlib finish");
    out.extend_from_slice(&png_chunk(*b"IDAT", &compressed));
    out.extend_from_slice(&png_chunk(*b"IEND", &[]));
    out
}

#[test]
fn converts_jpeg_rgba_png_and_indexed_png_into_multipage_pdf() {
    let landscape_jpg = sample_jpeg(800, 400);
    // 2x2 RGBA PNG with filter 0 on row 0 and filter 1 (Sub) on row 1, semi-transparent pixel
    let rgba_scanlines = vec![
        0, 255, 0, 0, 255, 0, 255, 0, 128, // row 0 (None)
        1, 0, 0, 255, 255, 10, 20, 30, 0, // row 1 (Sub)
    ];
    let rgba_png = build_png(2, 2, 6, None, None, &rgba_scanlines);
    // 2x1 Indexed Palette PNG with tRNS alpha table
    let indexed_png = build_png(
        2,
        1,
        3,
        Some(&[16, 19, 15, 217, 255, 67]),
        Some(&[255, 128]),
        &[0, 0, 1],
    );

    let pdf_bytes = images_to_pdf(
        &[landscape_jpg, rgba_png, indexed_png],
        &ImagesToPdfOptions::default(),
    )
    .expect("mixed images should convert to PDF");

    let info = inspect(&pdf_bytes).expect("generated PDF should inspect");
    assert_eq!(info.page_count, 3);
    // Page 1 was a landscape JPEG (800x400), so FitA4 chooses landscape A4 (841.89 x 595.28).
    assert!(info.pages[0].width > info.pages[0].height);
    assert!((info.pages[0].width - 841.89).abs() < 0.2);

    let doc = Document::load_mem(&pdf_bytes).expect("generated PDF should load");
    let mut dct_images = 0_usize;
    let mut smask_images = 0_usize;
    for object in doc.objects.values() {
        if let Object::Stream(stream) = object
            && stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image")
        {
            if stream.dict.get(b"Filter").and_then(Object::as_name).ok() == Some(b"DCTDecode") {
                dct_images += 1;
            }
            if stream.dict.get(b"SMask").is_ok() {
                smask_images += 1;
            }
        }
    }
    assert_eq!(dct_images, 1);
    assert_eq!(smask_images, 2);
}

#[test]
fn converts_real_png_with_original_dimensions_and_rejects_bad_inputs() {
    let real_png = include_bytes!("../../../apps/frontend/static/icon-192.png").to_vec();
    let pdf = images_to_pdf(
        &[real_png],
        &ImagesToPdfOptions {
            page_size: ImagePageSize::Original,
            margin_pt: 0.0,
        },
    )
    .expect("real PNG should convert cleanly");
    let info = inspect(&pdf).expect("inspect");
    assert_eq!(info.page_count, 1);
    assert!((info.pages[0].width - 192.0).abs() < 0.01);
    assert!((info.pages[0].height - 192.0).abs() < 0.01);

    assert_eq!(
        images_to_pdf(&[], &ImagesToPdfOptions::default()),
        Err(Error::NoImages)
    );
    assert!(matches!(
        images_to_pdf(&[b"not an image".to_vec()], &ImagesToPdfOptions::default()),
        Err(Error::InvalidImage { input_index: 0, .. })
    ));
}

#[test]
fn stamps_unicode_and_ascii_page_numbers_on_selected_pages() {
    let source = document_with_pages(&["alpha", "beta", "gamma"]);
    let stamped = page_numbers(
        &source,
        &[PageRange { start: 2, end: 3 }],
        &PageNumberOptions {
            template: "Pagină {page} din {total}".to_owned(),
            position: PageNumberPosition::BottomRight,
            start_number: 1,
            font_size: 12.0,
            margin_pt: 24.0,
            opacity: 0.9,
        },
    )
    .expect("Unicode page numbers should stamp");
    let output = Document::load_mem(&stamped).expect("stamped PDF");

    let page1 = normalize_text(&output.extract_text(&[1]).expect("page 1"));
    let page2 = normalize_text(&output.extract_text(&[2]).expect("page 2"));
    let page3 = normalize_text(&output.extract_text(&[3]).expect("page 3"));
    assert_eq!(page1, "alpha");
    assert!(page2.contains("Pagină 2 din 3"), "got: {page2:?}");
    assert!(page3.contains("Pagină 3 din 3"), "got: {page3:?}");

    assert!(matches!(
        page_numbers(
            &source,
            &[],
            &PageNumberOptions {
                template: String::new(),
                ..PageNumberOptions::default()
            }
        ),
        Err(Error::InvalidPageNumbers { .. })
    ));
}

#[test]
fn updates_and_clears_unicode_pdf_metadata_and_xmp() {
    let base = document_with_pages(&["doc"]);
    let mut doc = Document::load_mem(&base).expect("base PDF");
    let xmp_id = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        b"<x:xmpmeta/>".to_vec(),
    ));
    doc.catalog_mut().expect("catalog").set("Metadata", xmp_id);
    let mut source = Vec::new();
    doc.save_to(&mut source).expect("save");

    let updated = update_metadata(
        &source,
        &MetadataUpdate {
            title: Some("Raport financiar — Ștefan".to_owned()),
            author: Some("Alexandru".to_owned()),
            subject: Some("Buget 2026".to_owned()),
            keywords: Some("pdf, wasm, rust".to_owned()),
            creator: Some("PDF Editor WASM".to_owned()),
            producer: Some("pdf-engine".to_owned()),
            clear_xmp: true,
        },
    )
    .expect("metadata update should succeed");

    let info = inspect(&updated).expect("inspect updated PDF");
    assert_eq!(
        info.metadata.title.as_deref(),
        Some("Raport financiar — Ștefan")
    );
    assert_eq!(info.metadata.author.as_deref(), Some("Alexandru"));
    assert_eq!(info.metadata.subject.as_deref(), Some("Buget 2026"));
    assert_eq!(info.metadata.keywords.as_deref(), Some("pdf, wasm, rust"));
    assert_eq!(info.metadata.creator.as_deref(), Some("PDF Editor WASM"));
    assert_eq!(info.metadata.producer.as_deref(), Some("pdf-engine"));

    let updated_doc = Document::load_mem(&updated).expect("load updated PDF");
    assert!(
        updated_doc
            .catalog()
            .expect("catalog")
            .get(b"Metadata")
            .is_err()
    );

    // Partial update: clear author, preserve title.
    let partial = update_metadata(
        &updated,
        &MetadataUpdate {
            author: Some(String::new()),
            ..MetadataUpdate::default()
        },
    )
    .expect("partial metadata update should succeed");
    let partial_info = inspect(&partial).expect("inspect partial");
    assert_eq!(
        partial_info.metadata.title.as_deref(),
        Some("Raport financiar — Ștefan")
    );
    assert_eq!(partial_info.metadata.author, None);

    assert!(matches!(
        update_metadata(
            &source,
            &MetadataUpdate {
                title: Some("bad\0title".to_owned()),
                ..MetadataUpdate::default()
            }
        ),
        Err(Error::InvalidMetadata { .. })
    ));
}
