//! JavaScript boundary for the dedicated PDF Web Worker.

mod protocol;

use pdf_engine::{
    Error as EngineError, ZipFileEntry, annotate, compare_pdfs, compress, convert_to_pdfa2b,
    create_zip, crop, decrypt_pdf, delete_pages, encrypt_pdf, extract_images, extract_index_pages,
    extract_text, fill_form, finish_ocr, flatten, images_to_pdf, inspect, inspect_form_fields,
    merge, nup, page_numbers, prepare_ocr_pages, redact, render_pages, reorder, rotate,
    set_bookmarks, sign_pdf, split, update_metadata, validate_pdfa2b, verify_signatures, watermark,
};
use protocol::{Operation, PROTOCOL_VERSION, WorkerFile, WorkerRequest, WorkerResponse};
use wasm_bindgen::prelude::*;

/// Installs readable panic messages in the browser worker console.
#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
}

/// Process one versioned worker message.
///
/// JavaScript owns message transfer and invokes this function from a dedicated
/// worker. Keeping the event loop in JavaScript lets it transfer output
/// `ArrayBuffer`s without another copy.
#[wasm_bindgen]
pub fn handle_request(value: JsValue) -> JsValue {
    let started_at = js_sys::Date::now();
    let response = match serde_wasm_bindgen::from_value::<WorkerRequest>(value) {
        Ok(request) => process_request(request, || elapsed_ms(started_at)),
        Err(error) => WorkerResponse::error(
            "unknown".to_owned(),
            Operation::Unknown,
            "invalid_request",
            format!("worker request is invalid: {error}"),
            elapsed_ms(started_at),
        ),
    };

    serde_wasm_bindgen::to_value(&response).unwrap_or_else(|error| {
        JsValue::from_str(&format!("could not serialize worker response: {error}"))
    })
}

fn process_request(request: WorkerRequest, elapsed: impl Fn() -> u64) -> WorkerResponse {
    let protocol_version = request.protocol_version();
    let request_id = request.request_id().to_owned();
    let operation = request.operation();

    if protocol_version != PROTOCOL_VERSION {
        return WorkerResponse::error(
            request_id,
            operation,
            "unsupported_protocol",
            format!(
                "protocol version {protocol_version} is unsupported; expected {PROTOCOL_VERSION}"
            ),
            elapsed(),
        );
    }

    if let Some(specialized) = try_process_specialized(&request, &request_id, operation, &elapsed) {
        return specialized;
    }

    match execute_transform(request, operation) {
        Ok(files) => WorkerResponse::success(request_id, operation, files, elapsed()),
        Err(error) => engine_error_response(request_id, operation, &error, elapsed()),
    }
}

#[allow(clippy::too_many_lines)]
fn try_process_specialized(
    request: &WorkerRequest,
    request_id: &str,
    operation: Operation,
    elapsed: &impl Fn() -> u64,
) -> Option<WorkerResponse> {
    match request {
        WorkerRequest::Compare {
            documents, options, ..
        } => Some(match documents.as_slice() {
            [first, second] => match compare_pdfs(first, second, options) {
                Ok(result) => WorkerResponse::compared(
                    request_id.to_owned(),
                    WorkerFile::rendered_pages(result.diff_images),
                    result.report,
                    elapsed(),
                ),
                Err(error) => {
                    engine_error_response(request_id.to_owned(), operation, &error, elapsed())
                }
            },
            _ => engine_error_response(
                request_id.to_owned(),
                operation,
                &EngineError::CompareFailed {
                    reason: "comparison requires exactly two PDFs".to_owned(),
                },
                elapsed(),
            ),
        }),
        WorkerRequest::Ocr {
            document,
            ranges,
            options,
            recognized,
            ..
        } => Some(
            match finish_ocr(document, ranges, options, recognized.clone()) {
                Ok(result) => {
                    let mut files = vec![WorkerFile::text_file("ocr-text.txt", result.text)];
                    if let Some(pdf) = result.pdf {
                        files.extend(WorkerFile::pdf_files(operation, vec![pdf]));
                    }
                    WorkerResponse::ocr_completed(
                        request_id.to_owned(),
                        files,
                        result.report,
                        elapsed(),
                    )
                }
                Err(error) => {
                    engine_error_response(request_id.to_owned(), operation, &error, elapsed())
                }
            },
        ),
        WorkerRequest::Inspect { document, .. } => Some(match inspect(document) {
            Ok(info) => WorkerResponse::inspected(request_id.to_owned(), info, elapsed()),
            Err(error) => {
                engine_error_response(request_id.to_owned(), operation, &error, elapsed())
            }
        }),
        WorkerRequest::InspectForms { document, .. } => Some(match inspect_form_fields(document) {
            Ok(fields) => WorkerResponse::forms_inspected(request_id.to_owned(), fields, elapsed()),
            Err(error) => {
                engine_error_response(request_id.to_owned(), operation, &error, elapsed())
            }
        }),
        WorkerRequest::VerifySignatures {
            document,
            trusted_roots_pem,
            ..
        } => Some(
            match verify_signatures(document, trusted_roots_pem.as_deref()) {
                Ok(report) => WorkerResponse::verified(request_id.to_owned(), report, elapsed()),
                Err(error) => {
                    engine_error_response(request_id.to_owned(), operation, &error, elapsed())
                }
            },
        ),
        WorkerRequest::PdfA {
            document, options, ..
        } => {
            #[allow(unused_mut)]
            let mut opts = options.clone();
            #[cfg(target_arch = "wasm32")]
            if opts.timestamp_unix.is_none() {
                #[allow(clippy::cast_possible_truncation)]
                let unix_secs = (js_sys::Date::now() / 1_000.0).floor() as i64;
                opts.timestamp_unix = Some(unix_secs);
            }
            Some(match convert_to_pdfa2b(document, &opts) {
                Ok(converted) => WorkerResponse::pdfa_converted(
                    request_id.to_owned(),
                    WorkerFile::pdf_files(operation, vec![converted.pdf]),
                    converted.report,
                    elapsed(),
                ),
                Err(error) => {
                    engine_error_response(request_id.to_owned(), operation, &error, elapsed())
                }
            })
        }
        WorkerRequest::ValidatePdfA { document, .. } => Some(match validate_pdfa2b(document) {
            Ok(report) => WorkerResponse::pdfa_validated(request_id.to_owned(), report, elapsed()),
            Err(error) => {
                engine_error_response(request_id.to_owned(), operation, &error, elapsed())
            }
        }),
        _ => None,
    }
}

#[allow(clippy::too_many_lines)]
fn execute_transform(
    request: WorkerRequest,
    operation: Operation,
) -> pdf_engine::Result<Vec<WorkerFile>> {
    match request {
        WorkerRequest::Merge { documents, .. } => single_pdf(operation, merge(&to_vecs(documents))),
        WorkerRequest::Split {
            document, ranges, ..
        } => split(&document, &ranges).map(|files| WorkerFile::pdf_files(operation, files)),
        WorkerRequest::Rotate {
            document,
            ranges,
            angle_degrees,
            ..
        } => single_pdf(operation, rotate(&document, &ranges, angle_degrees)),
        WorkerRequest::Reorder {
            document, order, ..
        } => single_pdf(operation, reorder(&document, &order)),
        WorkerRequest::Crop {
            document,
            ranges,
            rectangle,
            ..
        } => single_pdf(operation, crop(&document, &ranges, rectangle)),
        WorkerRequest::Watermark {
            document,
            ranges,
            options,
            ..
        } => single_pdf(operation, watermark(&document, &ranges, &options)),
        WorkerRequest::ExtractText {
            document,
            index_pages: true,
            ..
        } => extract_index_pages(&document).map(|pages| {
            pages
                .into_iter()
                .map(|(number, text)| {
                    let mut file = WorkerFile::text_file(&format!("page-{number}.txt"), text);
                    file.page_number = Some(number);
                    file
                })
                .collect()
        }),
        WorkerRequest::ExtractText {
            document, ranges, ..
        } => extract_text(&document, &ranges).map(|text| vec![WorkerFile::extracted_text(text)]),
        WorkerRequest::Flatten { document, .. } => single_pdf(operation, flatten(&document)),
        WorkerRequest::Compress {
            document, options, ..
        } => single_pdf(operation, compress(&document, &options)),
        WorkerRequest::DeletePages {
            document, ranges, ..
        } => single_pdf(operation, delete_pages(&document, &ranges)),
        WorkerRequest::ImagesToPdf {
            images, options, ..
        } => single_pdf(operation, images_to_pdf(&to_vecs(images), &options)),
        WorkerRequest::PageNumbers {
            document,
            ranges,
            options,
            ..
        } => single_pdf(operation, page_numbers(&document, &ranges, &options)),
        WorkerRequest::UpdateMetadata {
            document, update, ..
        } => single_pdf(operation, update_metadata(&document, &update)),
        WorkerRequest::Redact {
            document, regions, ..
        } => single_pdf(operation, redact(&document, &regions)),
        WorkerRequest::ExtractImages {
            document, ranges, ..
        } => extract_images(&document, &ranges).map(WorkerFile::extracted_images),
        WorkerRequest::RenderPages {
            document,
            ranges,
            options,
            ..
        } => render_pages(&document, &ranges, &options).map(WorkerFile::rendered_pages),
        WorkerRequest::Encrypt {
            document, options, ..
        } => single_pdf(operation, encrypt_pdf(&document, &options)),
        WorkerRequest::Decrypt {
            document, password, ..
        } => single_pdf(operation, decrypt_pdf(&document, &password)),
        WorkerRequest::Sign {
            document, options, ..
        } => execute_sign(&document, options, operation),
        WorkerRequest::BundleZip {
            archive_name,
            files,
            ..
        } => execute_bundle_zip(archive_name.as_deref(), files),
        WorkerRequest::Annotate {
            document,
            annotations,
            ..
        } => single_pdf(operation, annotate(&document, &annotations)),
        WorkerRequest::FillForm {
            document, options, ..
        } => single_pdf(operation, fill_form(&document, &options)),
        WorkerRequest::Nup {
            document, options, ..
        } => single_pdf(operation, nup(&document, &options)),
        WorkerRequest::SetBookmarks {
            document, entries, ..
        } => single_pdf(operation, set_bookmarks(&document, &entries)),
        WorkerRequest::OcrRender {
            document,
            ranges,
            options,
            ..
        } => prepare_ocr_pages(&document, &ranges, &options).map(WorkerFile::rendered_pages),
        WorkerRequest::Inspect { .. }
        | WorkerRequest::Ocr { .. }
        | WorkerRequest::Compare { .. }
        | WorkerRequest::InspectForms { .. }
        | WorkerRequest::VerifySignatures { .. }
        | WorkerRequest::PdfA { .. }
        | WorkerRequest::ValidatePdfA { .. } => unreachable!(),
    }
}

fn single_pdf(
    operation: Operation,
    result: pdf_engine::Result<Vec<u8>>,
) -> pdf_engine::Result<Vec<WorkerFile>> {
    result.map(|bytes| WorkerFile::pdf_files(operation, vec![bytes]))
}

fn to_vecs(buffers: Vec<serde_bytes::ByteBuf>) -> Vec<Vec<u8>> {
    buffers
        .into_iter()
        .map(serde_bytes::ByteBuf::into_vec)
        .collect()
}

fn execute_sign(
    document: &[u8],
    #[allow(unused_mut)] mut options: pdf_engine::SignOptions,
    operation: Operation,
) -> pdf_engine::Result<Vec<WorkerFile>> {
    #[cfg(target_arch = "wasm32")]
    if options.signing_time_unix.is_none() {
        #[allow(clippy::cast_possible_truncation)]
        let unix_secs = (js_sys::Date::now() / 1_000.0).floor() as i64;
        options.signing_time_unix = Some(unix_secs);
    }
    sign_pdf(document, &options).map(|signed| {
        let mut files = WorkerFile::pdf_files(operation, vec![signed.signed_pdf]);
        if let Some(cert_pem) = signed.generated_certificate_pem {
            files.push(WorkerFile::pem_certificate(cert_pem.into_bytes()));
        }
        files
    })
}

fn execute_bundle_zip(
    archive_name: Option<&str>,
    files: Vec<protocol::WorkerZipInput>,
) -> pdf_engine::Result<Vec<WorkerFile>> {
    let entries = files
        .into_iter()
        .map(|item| ZipFileEntry {
            name: item.name,
            bytes: item.bytes.into_vec(),
        })
        .collect::<Vec<_>>();
    let name = archive_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || "pdf-editor-archive.zip".to_owned(),
            |raw| {
                if raw
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("zip"))
                {
                    raw.to_owned()
                } else {
                    format!("{raw}.zip")
                }
            },
        );
    create_zip(&entries).map(|bytes| vec![WorkerFile::zip_archive(name, bytes)])
}

fn engine_error_response(
    request_id: String,
    operation: Operation,
    error: &EngineError,
    duration_ms: u64,
) -> WorkerResponse {
    WorkerResponse::error(
        request_id,
        operation,
        error.code(),
        error.to_string(),
        duration_ms,
    )
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn elapsed_ms(started_at: f64) -> u64 {
    (js_sys::Date::now() - started_at).max(0.0).round() as u64
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use pdf_engine::{
        AnnotationItem, CompressOptions, EncryptOptions, ImagesToPdfOptions, MetadataUpdate,
        PageNumberOptions, PageRange, PdfAConvertOptions, PdfRect, RedactionRegion, RenderOptions,
        SignOptions, WatermarkOptions,
    };
    use protocol::WorkerZipInput;
    use serde_bytes::ByteBuf;

    use super::*;

    /// Build a minimal valid PDF 1.4 document with `count` pages using standard Helvetica.
    fn sample_pdf(pages: &[&str]) -> Vec<u8> {
        let mut objects: Vec<String> = Vec::new();
        // Object 1: Catalog -> Pages (2)
        objects.push("<< /Type /Catalog /Pages 2 0 R >>".to_owned());
        // Object 2: Pages placeholder
        objects.push(String::new());
        // Object 3: Font
        objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned());

        let mut kids = String::new();
        for text in pages {
            let content = format!("BT /F1 18 Tf 72 720 Td ({text}) Tj ET");
            let content_id = objects.len() + 1;
            objects.push(format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ));
            let page_id = objects.len() + 1;
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>"
            ));
            let _ = write!(kids, "{page_id} 0 R ");
        }
        objects[1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.trim(),
            pages.len()
        );

        let mut out = String::from("%PDF-1.4\n");
        let mut offsets = Vec::with_capacity(objects.len());
        for (index, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            let _ = write!(out, "{} 0 obj\n{body}\nendobj\n", index + 1);
        }
        let xref_offset = out.len();
        let _ = writeln!(out, "xref\n0 {}", objects.len() + 1);
        out.push_str("0000000000 65535 f \n");
        for offset in offsets {
            let _ = writeln!(out, "{offset:010} 00000 n ");
        }
        let _ = write!(
            out,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            objects.len() + 1
        );
        out.into_bytes()
    }

    #[test]
    fn rejects_unsupported_protocol_version() {
        let request = WorkerRequest::Inspect {
            protocol_version: PROTOCOL_VERSION + 1,
            request_id: "req-version".to_owned(),
            document: ByteBuf::from(sample_pdf(&["hello"])),
        };
        match process_request(request, || 4) {
            WorkerResponse::Error {
                request_id,
                operation,
                code,
                duration_ms,
                ..
            } => {
                assert_eq!(request_id, "req-version");
                assert_eq!(operation, Operation::Inspect);
                assert_eq!(code, "unsupported_protocol");
                assert_eq!(duration_ms, 4);
            }
            other => panic!("expected error response, got {other:?}"),
        }
    }

    #[test]
    fn inspects_document_metadata_and_pages() {
        let request = WorkerRequest::Inspect {
            protocol_version: PROTOCOL_VERSION,
            request_id: "req-inspect".to_owned(),
            document: ByteBuf::from(sample_pdf(&["one", "two"])),
        };
        match process_request(request, || 3) {
            WorkerResponse::Inspected {
                request_id,
                operation,
                info,
                duration_ms,
                ..
            } => {
                assert_eq!(request_id, "req-inspect");
                assert_eq!(operation, Operation::Inspect);
                assert_eq!(info.page_count, 2);
                assert_eq!(info.pages.len(), 2);
                assert_eq!(duration_ms, 3);
            }
            other => panic!("expected inspected response, got {other:?}"),
        }
    }

    #[test]
    fn compresses_and_deletes_pages_over_worker_protocol() {
        let repeated = "local wasm compression test ".repeat(40);
        let source = sample_pdf(&[&repeated, "second", "third"]);

        let compress_response = process_request(
            WorkerRequest::Compress {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-compress".to_owned(),
                document: ByteBuf::from(source.clone()),
                options: CompressOptions {
                    strip_metadata: true,
                },
            },
            || 12,
        );
        let compressed_bytes = match compress_response {
            WorkerResponse::Success {
                operation,
                mut files,
                ..
            } => {
                assert_eq!(operation, Operation::Compress);
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].name, "compress-1.pdf");
                assert_eq!(files[0].mime_type, "application/pdf");
                files.remove(0).bytes
            }
            other => panic!("expected compress success, got {other:?}"),
        };
        assert!(compressed_bytes.len() < source.len());

        let delete_response = process_request(
            WorkerRequest::DeletePages {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-delete".to_owned(),
                document: ByteBuf::from(compressed_bytes),
                ranges: vec![PageRange { start: 2, end: 2 }],
            },
            || 8,
        );
        match delete_response {
            WorkerResponse::Success {
                operation, files, ..
            } => {
                assert_eq!(operation, Operation::DeletePages);
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].name, "delete-pages-1.pdf");
                let info = inspect(&files[0].bytes).expect("deleted PDF should inspect");
                assert_eq!(info.page_count, 2);
            }
            other => panic!("expected delete success, got {other:?}"),
        }
    }

    #[test]
    fn maps_engine_errors_to_stable_worker_error_codes() {
        let invalid = process_request(
            WorkerRequest::Flatten {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-bad".to_owned(),
                document: ByteBuf::from(b"not a pdf".to_vec()),
            },
            || 1,
        );
        assert!(matches!(
            invalid,
            WorkerResponse::Error { ref code, .. } if code == "invalid_pdf"
        ));

        let delete_all = process_request(
            WorkerRequest::DeletePages {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-all".to_owned(),
                document: ByteBuf::from(sample_pdf(&["only"])),
                ranges: vec![PageRange { start: 1, end: 1 }],
            },
            || 2,
        );
        assert!(matches!(
            delete_all,
            WorkerResponse::Error { ref code, .. } if code == "cannot_delete_all_pages"
        ));
    }

    #[test]
    fn executes_images_to_pdf_page_numbers_metadata_and_unicode_watermark() {
        let png = include_bytes!("../../frontend/static/icon-192.png").to_vec();
        let img_res = process_request(
            WorkerRequest::ImagesToPdf {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-img".to_owned(),
                images: vec![ByteBuf::from(png)],
                options: ImagesToPdfOptions::default(),
            },
            || 5,
        );
        let pdf_from_img = match img_res {
            WorkerResponse::Success {
                operation,
                mut files,
                ..
            } => {
                assert_eq!(operation, Operation::ImagesToPdf);
                assert_eq!(files[0].name, "images-to-pdf-1.pdf");
                files.remove(0).bytes
            }
            other => panic!("expected images_to_pdf success, got {other:?}"),
        };

        let numbered = match process_request(
            WorkerRequest::PageNumbers {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-num".to_owned(),
                document: ByteBuf::from(pdf_from_img),
                ranges: Vec::new(),
                options: PageNumberOptions {
                    template: "Pagină {page} / {total}".to_owned(),
                    ..PageNumberOptions::default()
                },
            },
            || 6,
        ) {
            WorkerResponse::Success {
                operation,
                mut files,
                ..
            } => {
                assert_eq!(operation, Operation::PageNumbers);
                assert_eq!(files[0].name, "page-numbers-1.pdf");
                files.remove(0).bytes
            }
            other => panic!("expected page_numbers success, got {other:?}"),
        };

        let watermarked = match process_request(
            WorkerRequest::Watermark {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-wm".to_owned(),
                document: ByteBuf::from(numbered),
                ranges: Vec::new(),
                options: WatermarkOptions {
                    text: "CONFIDENȚIAL".to_owned(),
                    x: 80.0,
                    y: 300.0,
                    font_size: 36.0,
                    rotation_degrees: 30.0,
                    opacity: 0.25,
                },
            },
            || 7,
        ) {
            WorkerResponse::Success { mut files, .. } => files.remove(0).bytes,
            other => panic!("expected watermark success, got {other:?}"),
        };

        let with_meta = match process_request(
            WorkerRequest::UpdateMetadata {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-meta".to_owned(),
                document: ByteBuf::from(watermarked),
                update: MetadataUpdate {
                    title: Some("Document Ștefan".to_owned()),
                    keywords: Some("rust, wasm".to_owned()),
                    clear_xmp: true,
                    ..MetadataUpdate::default()
                },
            },
            || 4,
        ) {
            WorkerResponse::Success {
                operation,
                mut files,
                ..
            } => {
                assert_eq!(operation, Operation::UpdateMetadata);
                assert_eq!(files[0].name, "metadata-1.pdf");
                files.remove(0).bytes
            }
            other => panic!("expected update_metadata success, got {other:?}"),
        };

        let info = inspect(&with_meta).expect("final PDF should inspect");
        assert_eq!(info.page_count, 1);
        assert_eq!(info.metadata.title.as_deref(), Some("Document Ștefan"));
        assert_eq!(info.metadata.keywords.as_deref(), Some("rust, wasm"));
    }

    #[test]
    fn executes_redact_and_extract_images_over_worker_protocol() {
        let png = include_bytes!("../../frontend/static/icon-192.png").to_vec();
        let pdf_with_img = images_to_pdf(&[png], &ImagesToPdfOptions::default()).expect("pdf");

        match process_request(
            WorkerRequest::ExtractImages {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-extimg".to_owned(),
                document: ByteBuf::from(pdf_with_img),
                ranges: Vec::new(),
            },
            || 5,
        ) {
            WorkerResponse::Success {
                operation, files, ..
            } => {
                assert_eq!(operation, Operation::ExtractImages);
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].mime_type, "image/png");
                assert!(files[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));
            }
            other => panic!("expected extract_images success, got {other:?}"),
        }

        let secret_pdf = sample_pdf(&["TOP_SECRET_KEY"]);
        let redacted = match process_request(
            WorkerRequest::Redact {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-redact".to_owned(),
                document: ByteBuf::from(secret_pdf),
                regions: vec![RedactionRegion {
                    page: 1,
                    rectangle: PdfRect {
                        left: 60.0,
                        bottom: 705.0,
                        right: 300.0,
                        top: 745.0,
                    },
                }],
            },
            || 6,
        ) {
            WorkerResponse::Success {
                operation,
                mut files,
                ..
            } => {
                assert_eq!(operation, Operation::Redact);
                assert_eq!(files[0].name, "redacted-1.pdf");
                files.remove(0).bytes
            }
            other => panic!("expected redact success, got {other:?}"),
        };
        let text = extract_text(&redacted, &[]).expect("extract text");
        assert!(!text.contains("TOP_SECRET_KEY"));
    }

    #[test]
    fn executes_render_and_zip_over_worker_protocol() {
        let source = sample_pdf(&["Contract 2026", "Anexa 1"]);

        let rendered_files = match process_request(
            WorkerRequest::RenderPages {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-render".to_owned(),
                document: ByteBuf::from(source),
                ranges: Vec::new(),
                options: RenderOptions {
                    dpi: 72.0,
                    max_dimension_px: Some(240),
                    transparent_background: false,
                },
            },
            || 10,
        ) {
            WorkerResponse::Success {
                operation, files, ..
            } => {
                assert_eq!(operation, Operation::RenderPages);
                assert_eq!(files.len(), 2);
                assert_eq!(files[0].page_number, Some(1));
                assert!(files[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));
                files
            }
            other => panic!("expected render_pages success, got {other:?}"),
        };

        let zip_inputs = rendered_files
            .into_iter()
            .map(|f| WorkerZipInput {
                name: f.name,
                bytes: ByteBuf::from(f.bytes),
            })
            .collect();
        match process_request(
            WorkerRequest::BundleZip {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-zip".to_owned(),
                archive_name: Some("pages-bundle".to_owned()),
                files: zip_inputs,
            },
            || 3,
        ) {
            WorkerResponse::Success {
                operation, files, ..
            } => {
                assert_eq!(operation, Operation::BundleZip);
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].name, "pages-bundle.zip");
                assert_eq!(files[0].mime_type, "application/zip");
                assert!(files[0].bytes.starts_with(b"PK\x03\x04"));
            }
            other => panic!("expected bundle_zip success, got {other:?}"),
        }
    }

    #[test]
    fn executes_encrypt_and_decrypt_over_worker_protocol() {
        let source = sample_pdf(&["Contract 2026"]);

        let encrypted = match process_request(
            WorkerRequest::Encrypt {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-enc".to_owned(),
                document: ByteBuf::from(source),
                options: EncryptOptions {
                    user_password: "parola-tare".to_owned(),
                    ..EncryptOptions::default()
                },
            },
            || 8,
        ) {
            WorkerResponse::Success {
                operation,
                mut files,
                ..
            } => {
                assert_eq!(operation, Operation::Encrypt);
                files.remove(0).bytes
            }
            other => panic!("expected encrypt success, got {other:?}"),
        };

        assert!(matches!(
            process_request(
                WorkerRequest::Decrypt {
                    protocol_version: PROTOCOL_VERSION,
                    request_id: "req-bad-pass".to_owned(),
                    document: ByteBuf::from(encrypted.clone()),
                    password: "wrong".to_owned(),
                },
                || 4,
            ),
            WorkerResponse::Error { ref code, .. } if code == "incorrect_password"
        ));

        match process_request(
            WorkerRequest::Decrypt {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-dec".to_owned(),
                document: ByteBuf::from(encrypted),
                password: "parola-tare".to_owned(),
            },
            || 7,
        ) {
            WorkerResponse::Success {
                operation, files, ..
            } => {
                assert_eq!(operation, Operation::Decrypt);
                assert!(!inspect(&files[0].bytes).expect("inspect").encrypted);
            }
            other => panic!("expected decrypt success, got {other:?}"),
        }
    }

    #[test]
    fn executes_sign_and_verify_over_worker_protocol() {
        let source = sample_pdf(&["Contract 2026"]);
        let (signed_pdf, cert_pem) = match process_request(
            WorkerRequest::Sign {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-sign".to_owned(),
                document: ByteBuf::from(source),
                options: SignOptions {
                    signer_name: "Alexandru".to_owned(),
                    reason: Some("Aprobare".to_owned()),
                    signing_time_unix: Some(1_767_000_000),
                    ..SignOptions::default()
                },
            },
            || 12,
        ) {
            WorkerResponse::Success {
                operation,
                mut files,
                ..
            } => {
                assert_eq!(operation, Operation::Sign);
                assert_eq!(files.len(), 2);
                assert_eq!(files[0].name, "signed-1.pdf");
                assert_eq!(files[1].name, "signer-certificate.pem");
                let pem = String::from_utf8(files.remove(1).bytes).unwrap();
                let pdf = files.remove(0).bytes;
                (pdf, pem)
            }
            other => panic!("expected sign success, got {other:?}"),
        };

        match process_request(
            WorkerRequest::VerifySignatures {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-verify".to_owned(),
                document: ByteBuf::from(signed_pdf),
                trusted_roots_pem: Some(cert_pem),
            },
            || 9,
        ) {
            WorkerResponse::Verified {
                operation, report, ..
            } => {
                assert_eq!(operation, Operation::VerifySignatures);
                assert_eq!(report.signature_count, 1);
                assert!(report.all_intact);
                assert!(report.signatures[0].trusted_by_root);
            }
            other => panic!("expected verified response, got {other:?}"),
        }
    }

    #[test]
    fn executes_annotate_inspect_forms_and_pdfa_over_worker_protocol() {
        let source = sample_pdf(&["Document PDF/A"]);

        // 1. Annotate with text + freehand stroke.
        let annotated = match process_request(
            WorkerRequest::Annotate {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-ann".to_owned(),
                document: ByteBuf::from(source),
                annotations: vec![
                    AnnotationItem::Text {
                        page: 1,
                        x: 72.0,
                        y: 660.0,
                        text: "Aprobat Ștefan".to_owned(),
                        font_size: 14.0,
                        color: [0.1, 0.2, 0.6],
                        opacity: 1.0,
                    },
                    AnnotationItem::Freehand {
                        page: 1,
                        points: vec![[70.0, 600.0], [150.0, 620.0]],
                        stroke_color: [0.0, 0.0, 0.0],
                        line_width: 2.0,
                        opacity: 1.0,
                    },
                ],
            },
            || 8,
        ) {
            WorkerResponse::Success {
                operation,
                mut files,
                ..
            } => {
                assert_eq!(operation, Operation::Annotate);
                assert_eq!(files[0].name, "annotated-1.pdf");
                files.remove(0).bytes
            }
            other => panic!("expected annotate success, got {other:?}"),
        };

        // 2. Inspect forms on non-form PDF returns empty vec cleanly.
        match process_request(
            WorkerRequest::InspectForms {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-forms".to_owned(),
                document: ByteBuf::from(annotated.clone()),
            },
            || 2,
        ) {
            WorkerResponse::FormsInspected {
                operation, fields, ..
            } => {
                assert_eq!(operation, Operation::InspectForms);
                assert!(fields.is_empty());
            }
            other => panic!("expected forms_inspected, got {other:?}"),
        }

        // 3. Convert to PDF/A-2b and validate compliance.
        let pdfa_bytes = match process_request(
            WorkerRequest::PdfA {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-pdfa".to_owned(),
                document: ByteBuf::from(annotated),
                options: PdfAConvertOptions {
                    title: Some("Arhivă 2026".to_owned()),
                    author: Some("Alexandru".to_owned()),
                    timestamp_unix: Some(1_767_000_000),
                },
            },
            || 15,
        ) {
            WorkerResponse::PdfAConverted {
                operation,
                mut files,
                report,
                ..
            } => {
                assert_eq!(operation, Operation::PdfA);
                assert_eq!(files[0].name, "pdfa-2b-1.pdf");
                assert!(report.compliant, "report: {report:?}");
                files.remove(0).bytes
            }
            other => panic!("expected pdfa_converted, got {other:?}"),
        };

        match process_request(
            WorkerRequest::ValidatePdfA {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-val-pdfa".to_owned(),
                document: ByteBuf::from(pdfa_bytes),
            },
            || 4,
        ) {
            WorkerResponse::PdfAValidated {
                operation, report, ..
            } => {
                assert_eq!(operation, Operation::ValidatePdfA);
                assert!(report.compliant);
            }
            other => panic!("expected pdfa_validated, got {other:?}"),
        }
    }
    #[test]
    fn compares_and_imposes_pages_over_worker_protocol() {
        let first = sample_pdf(&["Original", "Unchanged"]);
        let second = sample_pdf(&["Revised", "Unchanged"]);
        match process_request(
            WorkerRequest::Compare {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-compare".to_owned(),
                documents: vec![ByteBuf::from(first.clone()), ByteBuf::from(second)],
                options: pdf_engine::CompareOptions::default(),
            },
            || 9,
        ) {
            WorkerResponse::Compared {
                operation,
                files,
                report,
                ..
            } => {
                assert_eq!(operation, Operation::Compare);
                assert_eq!(report.changed_pages, 1);
                assert_eq!(files.len(), 2);
                assert_eq!(files[0].name, "diff-page-1.png");
                assert_eq!(files[0].mime_type, "image/png");
                assert_eq!(files[0].page_number, Some(1));
            }
            other => panic!("expected comparison report, got {other:?}"),
        }
        assert!(matches!(
            process_request(WorkerRequest::Compare {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-count".to_owned(),
                documents: vec![ByteBuf::from(first.clone())],
                options: pdf_engine::CompareOptions::default(),
            }, || 1),
            WorkerResponse::Error { ref code, .. } if code == "compare_failed"
        ));
        let imposed = match process_request(
            WorkerRequest::Nup {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-nup".to_owned(),
                document: ByteBuf::from(first),
                options: pdf_engine::NupOptions::default(),
            },
            || 4,
        ) {
            WorkerResponse::Success {
                operation,
                mut files,
                ..
            } => {
                assert_eq!(operation, Operation::Nup);
                assert_eq!(files[0].name, "nup-1.pdf");
                assert_eq!(inspect(&files[0].bytes).unwrap().page_count, 1);
                files.remove(0).bytes
            }
            other => panic!("expected N-Up output, got {other:?}"),
        };
        match process_request(
            WorkerRequest::SetBookmarks {
                protocol_version: PROTOCOL_VERSION,
                request_id: "req-bookmarks".to_owned(),
                document: ByteBuf::from(imposed),
                entries: vec![pdf_engine::BookmarkEntry {
                    title: "Cuprins".to_owned(),
                    page: 1,
                    depth: 0,
                }],
            },
            || 3,
        ) {
            WorkerResponse::Success {
                operation, files, ..
            } => {
                assert_eq!(operation, Operation::SetBookmarks);
                assert_eq!(files[0].name, "bookmarks-1.pdf");
                assert_eq!(inspect(&files[0].bytes).unwrap().page_count, 1);
            }
            other => panic!("expected bookmarks output, got {other:?}"),
        }
    }
}
