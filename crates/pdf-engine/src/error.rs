use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

/// Stable engine errors suitable for mapping to a worker/API error code.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("at least one PDF document is required")]
    NoDocuments,

    #[error("a merge accepts at most {max} documents")]
    TooManyDocuments { max: usize },

    #[error("at least one image is required")]
    NoImages,

    #[error("images_to_pdf accepts at most {max} images")]
    TooManyImages { max: usize },

    #[error("input image at index {input_index} is invalid: {reason}")]
    InvalidImage { input_index: usize, reason: String },

    #[error("operation input exceeds the {max_bytes} byte limit")]
    InputTooLarge { max_bytes: usize },

    #[error("input PDF at index {input_index} is invalid: {reason}")]
    InvalidPdf { input_index: usize, reason: String },

    #[error("input PDF at index {input_index} is encrypted; decrypt it before processing")]
    EncryptedPdf { input_index: usize },

    #[error("PDF document is not encrypted")]
    NotEncrypted,

    #[error("the supplied PDF password is incorrect")]
    IncorrectPassword,

    #[error("encryption options are invalid: {reason}")]
    InvalidEncryption { reason: String },

    #[error("ZIP archive request is invalid: {reason}")]
    InvalidZip { reason: String },

    #[error("input PDF at index {input_index} contains no pages")]
    EmptyPdf { input_index: usize },

    #[error("at least one page range is required")]
    NoPageRanges,

    #[error("cannot delete every page from the document")]
    CannotDeleteAllPages,

    #[error("page range {start}-{end} is outside the document's 1-{page_count} page bounds")]
    InvalidPageRange {
        start: u32,
        end: u32,
        page_count: u32,
    },

    #[error("rotation angle {angle_degrees} is invalid; use 90, 180, or 270 degrees")]
    InvalidRotation { angle_degrees: i16 },

    #[error("input PDF has an invalid page at number {page_number}: {reason}")]
    InvalidPage { page_number: u32, reason: String },

    #[error("page order is invalid: {reason}")]
    InvalidPageOrder { reason: String },

    #[error("crop rectangle is invalid: {reason}")]
    InvalidRectangle { reason: String },

    #[error("watermark is invalid: {reason}")]
    InvalidWatermark { reason: String },

    #[error("page number options are invalid: {reason}")]
    InvalidPageNumbers { reason: String },

    #[error("metadata update is invalid: {reason}")]
    InvalidMetadata { reason: String },

    #[error("redaction request is invalid: {reason}")]
    InvalidRedaction { reason: String },

    #[error("no extractable JPEG or PNG-compatible images were found in the selected pages")]
    NoExtractableImages,

    #[error("text extraction failed: {reason}")]
    TextExtractionFailed { reason: String },

    #[error("form flattening failed: {reason}")]
    FlattenFailed { reason: String },

    #[error("page rendering failed: {reason}")]
    RenderFailed { reason: String },

    #[error("PDF signing failed: {reason}")]
    InvalidSignature { reason: String },

    #[error("signature verification failed: {reason}")]
    VerificationFailed { reason: String },

    #[error("annotation request is invalid: {reason}")]
    InvalidAnnotation { reason: String },

    #[error("form operation failed: {reason}")]
    FormError { reason: String },

    #[error("PDF/A conversion or validation failed: {reason}")]
    PdfAError { reason: String },

    #[error("PDF visual comparison failed: {reason}")]
    CompareFailed { reason: String },

    #[error("N-Up layout request is invalid: {reason}")]
    InvalidNup { reason: String },

    #[error("bookmark outline request is invalid: {reason}")]
    InvalidBookmark { reason: String },

    #[error("OCR processing failed: {reason}")]
    OcrFailed { reason: String },

    #[error("could not write the output PDF: {0}")]
    WriteFailed(String),
}

impl Error {
    /// Machine-readable code kept stable across Rust and JavaScript boundaries.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NoDocuments => "no_documents",
            Self::TooManyDocuments { .. } => "too_many_documents",
            Self::NoImages => "no_images",
            Self::TooManyImages { .. } => "too_many_images",
            Self::InvalidImage { .. } => "invalid_image",
            Self::InputTooLarge { .. } => "input_too_large",
            Self::InvalidPdf { .. } => "invalid_pdf",
            Self::EncryptedPdf { .. } => "encrypted_pdf",
            Self::NotEncrypted => "not_encrypted",
            Self::IncorrectPassword => "incorrect_password",
            Self::InvalidEncryption { .. } => "invalid_encryption",
            Self::InvalidZip { .. } => "invalid_zip",
            Self::EmptyPdf { .. } => "empty_pdf",
            Self::NoPageRanges => "no_page_ranges",
            Self::CannotDeleteAllPages => "cannot_delete_all_pages",
            Self::InvalidPageRange { .. } => "invalid_page_range",
            Self::InvalidRotation { .. } => "invalid_rotation",
            Self::InvalidPage { .. } => "invalid_page",
            Self::InvalidPageOrder { .. } => "invalid_page_order",
            Self::InvalidRectangle { .. } => "invalid_rectangle",
            Self::InvalidWatermark { .. } => "invalid_watermark",
            Self::InvalidPageNumbers { .. } => "invalid_page_numbers",
            Self::InvalidMetadata { .. } => "invalid_metadata",
            Self::InvalidRedaction { .. } => "invalid_redaction",
            Self::NoExtractableImages => "no_extractable_images",
            Self::TextExtractionFailed { .. } => "text_extraction_failed",
            Self::FlattenFailed { .. } => "flatten_failed",
            Self::RenderFailed { .. } => "render_failed",
            Self::InvalidSignature { .. } => "invalid_signature",
            Self::VerificationFailed { .. } => "verification_failed",
            Self::InvalidAnnotation { .. } => "invalid_annotation",
            Self::FormError { .. } => "form_error",
            Self::PdfAError { .. } => "pdf_a_error",
            Self::CompareFailed { .. } => "compare_failed",
            Self::InvalidNup { .. } => "invalid_nup",
            Self::InvalidBookmark { .. } => "invalid_bookmark",
            Self::OcrFailed { .. } => "ocr_failed",
            Self::WriteFailed(_) => "write_failed",
        }
    }
}
