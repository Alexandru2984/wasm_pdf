//! Target-agnostic PDF processing primitives.
//!
//! This crate intentionally has no browser or server dependencies. Keeping the
//! document transformations here makes them testable on a native target while
//! the exact same code is compiled into the browser worker.

mod annotate;
mod bookmarks;
mod compare;
mod compress;
mod crop;
mod delete_pages;
mod error;
mod extract_images;
mod extract_text;
mod flatten;
mod forms;
mod images_to_pdf;
mod inspect;
mod merge;
mod metadata;
mod nup;
mod ocr;
mod page_numbers;
mod page_tree;
mod pdfa;
mod redact;
mod render;
mod reorder;
mod rotate;
mod security;
mod sign;
mod split;
mod ttf_subset;
mod watermark;
mod zip_archive;

pub use annotate::{AnnotationItem, MAX_ANNOTATIONS, annotate};
pub use bookmarks::{BookmarkEntry, set_bookmarks};
pub use compare::{
    CompareOptions, ComparePageImage, ComparePageSummary, CompareReport, CompareResult,
    MAX_COMPARE_PAGES, compare_pdfs,
};
pub use compress::{CompressOptions, compress};
pub use crop::{PdfRect, crop};
pub use delete_pages::delete_pages;
pub use error::{Error, Result};
pub use extract_images::{ExtractedImage, extract_images};
pub use extract_text::{MAX_INDEX_PAGES, MAX_INDEX_TEXT_BYTES, extract_index_pages, extract_text};
pub use flatten::flatten;
pub use forms::{FormFieldInfo, FormFieldType, FormFillOptions, fill_form, inspect_form_fields};
pub use images_to_pdf::{ImagePageSize, ImagesToPdfOptions, MAX_IMAGES, images_to_pdf};
pub use inspect::{DocumentInfo, DocumentMetadata, PageInfo, inspect};
pub use merge::merge;
pub use metadata::{MetadataUpdate, update_metadata};
pub use nup::{NupOptions, nup};
pub use ocr::{
    MAX_OCR_PAGES, OcrLanguage, OcrLayerStatus, OcrLine, OcrOptions, OcrPage, OcrPageSummary,
    OcrReport, OcrResult, finish_ocr, prepare_ocr_pages,
};
pub use page_numbers::{PageNumberOptions, PageNumberPosition, page_numbers};
pub use pdfa::{
    PdfACheckItem, PdfAConvertOptions, PdfAConvertResult, PdfAValidationReport, convert_to_pdfa2b,
    validate_pdfa2b,
};
pub use redact::{RedactionRegion, redact};
pub use render::{MAX_RENDER_PAGES, RenderOptions, RenderedPage, render_pages};
pub use reorder::reorder;
pub use rotate::rotate;
pub use security::{EncryptOptions, PdfPermissions, decrypt_pdf, encrypt_pdf};
pub use sign::{
    CertificateSummary, SignOptions, SignResult, SignatureVerificationReport, VerifiedSignature,
    VisibleSignatureStamp, sign_pdf, verify_signatures,
};
pub use split::{PageRange, split};
pub use watermark::{WatermarkOptions, watermark};
pub use zip_archive::{MAX_ZIP_ENTRIES, ZipFileEntry, create_zip};

/// Engine version exposed to all execution targets.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Maximum aggregate input accepted by a single worker operation (256 MiB).
pub const MAX_INPUT_BYTES: usize = 256 * 1024 * 1024;

/// Maximum number of documents accepted by one merge operation.
pub const MAX_MERGE_DOCUMENTS: usize = 64;

fn validate_input_size<'a>(documents: impl IntoIterator<Item = &'a [u8]>) -> Result<()> {
    let mut total = 0usize;
    for document in documents {
        total = total
            .checked_add(document.len())
            .ok_or(Error::InputTooLarge {
                max_bytes: MAX_INPUT_BYTES,
            })?;
        if total > MAX_INPUT_BYTES {
            return Err(Error::InputTooLarge {
                max_bytes: MAX_INPUT_BYTES,
            });
        }
    }
    Ok(())
}

fn load_document(bytes: &[u8], input_index: usize) -> Result<lopdf::Document> {
    let document = lopdf::Document::load_mem(bytes).map_err(|source| Error::InvalidPdf {
        input_index,
        reason: source.to_string(),
    })?;

    if document.is_encrypted() || document.was_encrypted() {
        return Err(Error::EncryptedPdf { input_index });
    }

    if document.get_pages().is_empty() {
        return Err(Error::EmptyPdf { input_index });
    }

    Ok(document)
}

fn save_document(document: &mut lopdf::Document) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    document
        .save_to(&mut bytes)
        .map_err(|source| Error::WriteFailed(source.to_string()))?;
    Ok(bytes)
}
