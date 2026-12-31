use crate::page_tree::selected_pages;
use crate::{Error, PageRange, Result, load_document, validate_input_size};

/// Maximum decompressed content inspected per page during text extraction.
const MAX_DECOMPRESSED_PAGE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum UTF-8 result returned to the UI for one operation.
const MAX_EXTRACTED_TEXT_BYTES: usize = 64 * 1024 * 1024;

/// Extract text from selected pages in document order.
///
/// An empty range list selects all pages. Text extraction reads existing PDF
/// text operators; scanned image-only documents require the separate OCR operation.
///
/// # Errors
///
/// Returns an error for invalid ranges, decompression/output limits, malformed
/// or encrypted PDF, unsupported font encodings, or oversized input.
pub fn extract_text(document: &[u8], ranges: &[PageRange]) -> Result<String> {
    validate_input_size([document])?;
    let source = load_document(document, 0)?;
    let page_count = u32::try_from(source.get_pages().len()).unwrap_or(u32::MAX);
    let pages = selected_pages(ranges, page_count)?
        .into_iter()
        .collect::<Vec<_>>();
    let text = source
        .extract_text_with_limit(&pages, MAX_DECOMPRESSED_PAGE_BYTES)
        .map_err(|error| Error::TextExtractionFailed {
            reason: error.to_string(),
        })?;
    if text.len() > MAX_EXTRACTED_TEXT_BYTES {
        return Err(Error::TextExtractionFailed {
            reason: format!("result exceeds the {MAX_EXTRACTED_TEXT_BYTES} byte output limit"),
        });
    }
    Ok(text)
}

/// RAG indexing limits. Extraction stays in the same browser worker used for PDFs.
pub const MAX_INDEX_PAGES: usize = 128;
pub const MAX_INDEX_TEXT_BYTES: usize = 128 * 1024;

/// Extract individual pages while retaining their one-based source page numbers.
/// Empty pages are returned so the caller can verify the complete page sequence.
///
/// # Errors
/// Returns an error for encrypted or malformed PDFs, more than 128 pages,
/// excessive extracted text, or invalid text streams.
pub fn extract_index_pages(document: &[u8]) -> Result<Vec<(u32, String)>> {
    validate_input_size([document])?;
    let source = load_document(document, 0)?;
    let pages = source.get_pages();
    if pages.len() > MAX_INDEX_PAGES {
        return Err(Error::TextExtractionFailed {
            reason: format!("indexing supports at most {MAX_INDEX_PAGES} pages"),
        });
    }
    let mut total = 0;
    let mut output = Vec::with_capacity(pages.len());
    for number in pages.keys().copied() {
        let text = source
            .extract_text_with_limit(&[number], MAX_DECOMPRESSED_PAGE_BYTES)
            .map_err(|error| Error::TextExtractionFailed {
                reason: error.to_string(),
            })?;
        total += text.len();
        if total > MAX_INDEX_TEXT_BYTES {
            return Err(Error::TextExtractionFailed {
                reason: format!("indexed text exceeds {MAX_INDEX_TEXT_BYTES} bytes"),
            });
        }
        output.push((number, text));
    }
    Ok(output)
}
