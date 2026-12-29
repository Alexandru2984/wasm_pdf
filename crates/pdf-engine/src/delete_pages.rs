use crate::page_tree::selected_pages;
use crate::{Error, PageRange, Result, load_document, save_document, validate_input_size};

/// Remove selected one-based inclusive page ranges from a PDF.
///
/// At least one page must remain in the resulting document; attempts to delete
/// every page are rejected instead of producing an invalid empty PDF.
///
/// # Errors
///
/// Returns an error for empty/invalid ranges, attempts to delete all pages,
/// oversized input, malformed or encrypted documents, or serialization failure.
pub fn delete_pages(document: &[u8], ranges: &[PageRange]) -> Result<Vec<u8>> {
    if ranges.is_empty() {
        return Err(Error::NoPageRanges);
    }
    validate_input_size([document])?;

    let mut output = load_document(document, 0)?;
    let page_count = u32::try_from(output.get_pages().len()).unwrap_or(u32::MAX);
    let selected = selected_pages(ranges, page_count)?;
    let expected_page_count = usize::try_from(page_count).unwrap_or(usize::MAX);
    if selected.len() >= expected_page_count {
        return Err(Error::CannotDeleteAllPages);
    }

    let pages_to_delete = selected.into_iter().collect::<Vec<_>>();
    output.delete_pages(&pages_to_delete);
    output.prune_objects();
    output.renumber_objects();

    save_document(&mut output)
}
