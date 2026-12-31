use pdf_engine::{
    AnnotationItem, BookmarkEntry, CompareOptions, CompareReport, CompressOptions, DocumentInfo,
    EncryptOptions, ExtractedImage, FormFieldInfo, FormFillOptions, ImagesToPdfOptions,
    MetadataUpdate, NupOptions, OcrOptions, OcrPage, OcrReport, PageNumberOptions, PageRange,
    PdfAConvertOptions, PdfAValidationReport, PdfRect, RedactionRegion, RenderOptions,
    RenderedPage, SignOptions, SignatureVerificationReport, WatermarkOptions,
};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;

#[derive(Debug, Deserialize)]
pub struct WorkerZipInput {
    pub name: String,
    pub bytes: serde_bytes::ByteBuf,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum WorkerRequest {
    Merge {
        protocol_version: u16,
        request_id: String,
        documents: Vec<serde_bytes::ByteBuf>,
    },
    Split {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
    },
    Rotate {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
        angle_degrees: i16,
    },
    Reorder {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        order: Vec<u32>,
    },
    Crop {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
        rectangle: PdfRect,
    },
    Watermark {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
        options: WatermarkOptions,
    },
    ExtractText {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
        #[serde(default)]
        index_pages: bool,
    },
    Flatten {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
    },
    Compress {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        #[serde(default)]
        options: CompressOptions,
    },
    DeletePages {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
    },
    ImagesToPdf {
        protocol_version: u16,
        request_id: String,
        images: Vec<serde_bytes::ByteBuf>,
        #[serde(default)]
        options: ImagesToPdfOptions,
    },
    PageNumbers {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
        #[serde(default)]
        options: PageNumberOptions,
    },
    UpdateMetadata {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        update: MetadataUpdate,
    },
    Redact {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        regions: Vec<RedactionRegion>,
    },
    ExtractImages {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
    },
    RenderPages {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        #[serde(default)]
        ranges: Vec<PageRange>,
        #[serde(default)]
        options: RenderOptions,
    },
    Encrypt {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        options: EncryptOptions,
    },
    Decrypt {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        password: String,
    },
    Sign {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        #[serde(default)]
        options: SignOptions,
    },
    VerifySignatures {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        #[serde(default)]
        trusted_roots_pem: Option<String>,
    },
    BundleZip {
        protocol_version: u16,
        request_id: String,
        #[serde(default)]
        archive_name: Option<String>,
        files: Vec<WorkerZipInput>,
    },
    Annotate {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        annotations: Vec<AnnotationItem>,
    },
    InspectForms {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
    },
    FillForm {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        options: FormFillOptions,
    },
    PdfA {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        #[serde(default)]
        options: PdfAConvertOptions,
    },
    ValidatePdfA {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
    },
    Compare {
        protocol_version: u16,
        request_id: String,
        documents: Vec<serde_bytes::ByteBuf>,
        #[serde(default)]
        options: CompareOptions,
    },
    Nup {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        #[serde(default)]
        options: NupOptions,
    },
    SetBookmarks {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        entries: Vec<BookmarkEntry>,
    },
    OcrRender {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
        options: OcrOptions,
    },
    Ocr {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
        ranges: Vec<PageRange>,
        options: OcrOptions,
        recognized: Vec<OcrPage>,
    },
    Inspect {
        protocol_version: u16,
        request_id: String,
        document: serde_bytes::ByteBuf,
    },
}

impl WorkerRequest {
    pub const fn protocol_version(&self) -> u16 {
        match self {
            Self::Merge {
                protocol_version, ..
            }
            | Self::Split {
                protocol_version, ..
            }
            | Self::Rotate {
                protocol_version, ..
            }
            | Self::Reorder {
                protocol_version, ..
            }
            | Self::Crop {
                protocol_version, ..
            }
            | Self::Watermark {
                protocol_version, ..
            }
            | Self::ExtractText {
                protocol_version, ..
            }
            | Self::Flatten {
                protocol_version, ..
            }
            | Self::Compress {
                protocol_version, ..
            }
            | Self::DeletePages {
                protocol_version, ..
            }
            | Self::ImagesToPdf {
                protocol_version, ..
            }
            | Self::PageNumbers {
                protocol_version, ..
            }
            | Self::UpdateMetadata {
                protocol_version, ..
            }
            | Self::Redact {
                protocol_version, ..
            }
            | Self::ExtractImages {
                protocol_version, ..
            }
            | Self::RenderPages {
                protocol_version, ..
            }
            | Self::Encrypt {
                protocol_version, ..
            }
            | Self::Decrypt {
                protocol_version, ..
            }
            | Self::Sign {
                protocol_version, ..
            }
            | Self::VerifySignatures {
                protocol_version, ..
            }
            | Self::BundleZip {
                protocol_version, ..
            }
            | Self::Annotate {
                protocol_version, ..
            }
            | Self::InspectForms {
                protocol_version, ..
            }
            | Self::FillForm {
                protocol_version, ..
            }
            | Self::PdfA {
                protocol_version, ..
            }
            | Self::ValidatePdfA {
                protocol_version, ..
            }
            | Self::Compare {
                protocol_version, ..
            }
            | Self::Nup {
                protocol_version, ..
            }
            | Self::SetBookmarks {
                protocol_version, ..
            }
            | Self::OcrRender {
                protocol_version, ..
            }
            | Self::Ocr {
                protocol_version, ..
            }
            | Self::Inspect {
                protocol_version, ..
            } => *protocol_version,
        }
    }

    pub fn request_id(&self) -> &str {
        match self {
            Self::Merge { request_id, .. }
            | Self::Split { request_id, .. }
            | Self::Rotate { request_id, .. }
            | Self::Reorder { request_id, .. }
            | Self::Crop { request_id, .. }
            | Self::Watermark { request_id, .. }
            | Self::ExtractText { request_id, .. }
            | Self::Flatten { request_id, .. }
            | Self::Compress { request_id, .. }
            | Self::DeletePages { request_id, .. }
            | Self::ImagesToPdf { request_id, .. }
            | Self::PageNumbers { request_id, .. }
            | Self::UpdateMetadata { request_id, .. }
            | Self::Redact { request_id, .. }
            | Self::ExtractImages { request_id, .. }
            | Self::RenderPages { request_id, .. }
            | Self::Encrypt { request_id, .. }
            | Self::Decrypt { request_id, .. }
            | Self::Sign { request_id, .. }
            | Self::VerifySignatures { request_id, .. }
            | Self::BundleZip { request_id, .. }
            | Self::Annotate { request_id, .. }
            | Self::InspectForms { request_id, .. }
            | Self::FillForm { request_id, .. }
            | Self::PdfA { request_id, .. }
            | Self::ValidatePdfA { request_id, .. }
            | Self::Compare { request_id, .. }
            | Self::Nup { request_id, .. }
            | Self::SetBookmarks { request_id, .. }
            | Self::OcrRender { request_id, .. }
            | Self::Ocr { request_id, .. }
            | Self::Inspect { request_id, .. } => request_id,
        }
    }

    pub const fn operation(&self) -> Operation {
        match self {
            Self::Merge { .. } => Operation::Merge,
            Self::Split { .. } => Operation::Split,
            Self::Rotate { .. } => Operation::Rotate,
            Self::Reorder { .. } => Operation::Reorder,
            Self::Crop { .. } => Operation::Crop,
            Self::Watermark { .. } => Operation::Watermark,
            Self::ExtractText { .. } => Operation::ExtractText,
            Self::Flatten { .. } => Operation::Flatten,
            Self::Compress { .. } => Operation::Compress,
            Self::DeletePages { .. } => Operation::DeletePages,
            Self::ImagesToPdf { .. } => Operation::ImagesToPdf,
            Self::PageNumbers { .. } => Operation::PageNumbers,
            Self::UpdateMetadata { .. } => Operation::UpdateMetadata,
            Self::Redact { .. } => Operation::Redact,
            Self::ExtractImages { .. } => Operation::ExtractImages,
            Self::RenderPages { .. } => Operation::RenderPages,
            Self::Encrypt { .. } => Operation::Encrypt,
            Self::Decrypt { .. } => Operation::Decrypt,
            Self::Sign { .. } => Operation::Sign,
            Self::VerifySignatures { .. } => Operation::VerifySignatures,
            Self::BundleZip { .. } => Operation::BundleZip,
            Self::Annotate { .. } => Operation::Annotate,
            Self::InspectForms { .. } => Operation::InspectForms,
            Self::FillForm { .. } => Operation::FillForm,
            Self::PdfA { .. } => Operation::PdfA,
            Self::ValidatePdfA { .. } => Operation::ValidatePdfA,
            Self::Compare { .. } => Operation::Compare,
            Self::Nup { .. } => Operation::Nup,
            Self::SetBookmarks { .. } => Operation::SetBookmarks,
            Self::OcrRender { .. } | Self::Ocr { .. } => Operation::Ocr,
            Self::Inspect { .. } => Operation::Inspect,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Merge,
    Split,
    Rotate,
    Reorder,
    Crop,
    Watermark,
    ExtractText,
    Flatten,
    Compress,
    DeletePages,
    ImagesToPdf,
    PageNumbers,
    UpdateMetadata,
    Redact,
    ExtractImages,
    RenderPages,
    Encrypt,
    Decrypt,
    Sign,
    VerifySignatures,
    BundleZip,
    Annotate,
    InspectForms,
    FillForm,
    PdfA,
    ValidatePdfA,
    Compare,
    Nup,
    SetBookmarks,
    Ocr,
    Inspect,
    Unknown,
}

impl Operation {
    pub const fn file_prefix(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Split => "split",
            Self::Rotate => "rotate",
            Self::Reorder => "reorder",
            Self::Crop => "crop",
            Self::Watermark => "watermark",
            Self::ExtractText => "extract-text",
            Self::Flatten => "flatten",
            Self::Compress => "compress",
            Self::DeletePages => "delete-pages",
            Self::ImagesToPdf => "images-to-pdf",
            Self::PageNumbers => "page-numbers",
            Self::UpdateMetadata => "metadata",
            Self::Redact => "redacted",
            Self::ExtractImages => "image",
            Self::RenderPages => "page",
            Self::Encrypt => "encrypted",
            Self::Decrypt => "decrypted",
            Self::Sign => "signed",
            Self::VerifySignatures => "verify",
            Self::BundleZip => "archive",
            Self::Annotate => "annotated",
            Self::InspectForms => "forms",
            Self::FillForm => "filled-form",
            Self::PdfA => "pdfa-2b",
            Self::ValidatePdfA => "pdfa-report",
            Self::Compare => "compare",
            Self::Nup => "nup",
            Self::SetBookmarks => "bookmarks",
            Self::Ocr => "ocr",
            Self::Inspect => "inspect",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WorkerResponse {
    Success {
        protocol_version: u16,
        request_id: String,
        operation: Operation,
        files: Vec<WorkerFile>,
        duration_ms: u64,
    },
    Inspected {
        protocol_version: u16,
        request_id: String,
        operation: Operation,
        info: DocumentInfo,
        duration_ms: u64,
    },
    Verified {
        protocol_version: u16,
        request_id: String,
        operation: Operation,
        report: SignatureVerificationReport,
        duration_ms: u64,
    },
    FormsInspected {
        protocol_version: u16,
        request_id: String,
        operation: Operation,
        fields: Vec<FormFieldInfo>,
        duration_ms: u64,
    },
    PdfAConverted {
        protocol_version: u16,
        request_id: String,
        operation: Operation,
        files: Vec<WorkerFile>,
        report: PdfAValidationReport,
        duration_ms: u64,
    },
    PdfAValidated {
        protocol_version: u16,
        request_id: String,
        operation: Operation,
        report: PdfAValidationReport,
        duration_ms: u64,
    },
    Compared {
        protocol_version: u16,
        request_id: String,
        operation: Operation,
        files: Vec<WorkerFile>,
        report: CompareReport,
        duration_ms: u64,
    },
    OcrCompleted {
        protocol_version: u16,
        request_id: String,
        operation: Operation,
        files: Vec<WorkerFile>,
        report: OcrReport,
        duration_ms: u64,
    },
    Error {
        protocol_version: u16,
        request_id: String,
        operation: Operation,
        code: String,
        message: String,
        duration_ms: u64,
    },
}

impl WorkerResponse {
    pub fn success(
        request_id: String,
        operation: Operation,
        files: Vec<WorkerFile>,
        duration_ms: u64,
    ) -> Self {
        Self::Success {
            protocol_version: PROTOCOL_VERSION,
            request_id,
            operation,
            files,
            duration_ms,
        }
    }

    pub fn inspected(request_id: String, info: DocumentInfo, duration_ms: u64) -> Self {
        Self::Inspected {
            protocol_version: PROTOCOL_VERSION,
            request_id,
            operation: Operation::Inspect,
            info,
            duration_ms,
        }
    }

    pub fn verified(
        request_id: String,
        report: SignatureVerificationReport,
        duration_ms: u64,
    ) -> Self {
        Self::Verified {
            protocol_version: PROTOCOL_VERSION,
            request_id,
            operation: Operation::VerifySignatures,
            report,
            duration_ms,
        }
    }

    pub fn forms_inspected(
        request_id: String,
        fields: Vec<FormFieldInfo>,
        duration_ms: u64,
    ) -> Self {
        Self::FormsInspected {
            protocol_version: PROTOCOL_VERSION,
            request_id,
            operation: Operation::InspectForms,
            fields,
            duration_ms,
        }
    }

    pub fn pdfa_converted(
        request_id: String,
        files: Vec<WorkerFile>,
        report: PdfAValidationReport,
        duration_ms: u64,
    ) -> Self {
        Self::PdfAConverted {
            protocol_version: PROTOCOL_VERSION,
            request_id,
            operation: Operation::PdfA,
            files,
            report,
            duration_ms,
        }
    }

    pub fn pdfa_validated(
        request_id: String,
        report: PdfAValidationReport,
        duration_ms: u64,
    ) -> Self {
        Self::PdfAValidated {
            protocol_version: PROTOCOL_VERSION,
            request_id,
            operation: Operation::ValidatePdfA,
            report,
            duration_ms,
        }
    }

    pub fn compared(
        request_id: String,
        files: Vec<WorkerFile>,
        report: CompareReport,
        duration_ms: u64,
    ) -> Self {
        Self::Compared {
            protocol_version: PROTOCOL_VERSION,
            request_id,
            operation: Operation::Compare,
            files,
            report,
            duration_ms,
        }
    }

    pub fn ocr_completed(
        request_id: String,
        files: Vec<WorkerFile>,
        report: OcrReport,
        duration_ms: u64,
    ) -> Self {
        Self::OcrCompleted {
            protocol_version: PROTOCOL_VERSION,
            request_id,
            operation: Operation::Ocr,
            files,
            report,
            duration_ms,
        }
    }

    pub fn error(
        request_id: String,
        operation: Operation,
        code: impl Into<String>,
        message: String,
        duration_ms: u64,
    ) -> Self {
        Self::Error {
            protocol_version: PROTOCOL_VERSION,
            request_id,
            operation,
            code: code.into(),
            message,
            duration_ms,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct WorkerFile {
    pub name: String,
    pub mime_type: String,
    #[serde(with = "serde_bytes")]
    pub bytes: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

impl WorkerFile {
    pub fn pdf_files(operation: Operation, files: Vec<Vec<u8>>) -> Vec<Self> {
        let prefix = operation.file_prefix();
        files
            .into_iter()
            .enumerate()
            .map(|(index, bytes)| Self {
                name: format!("{prefix}-{}.pdf", index + 1),
                mime_type: "application/pdf".to_owned(),
                bytes,
                page_number: None,
                width: None,
                height: None,
            })
            .collect()
    }

    pub fn extracted_text(text: String) -> Self {
        Self::text_file("extract-text.txt", text)
    }

    pub fn text_file(name: &str, text: String) -> Self {
        Self {
            name: name.to_owned(),
            mime_type: "text/plain;charset=utf-8".to_owned(),
            bytes: text.into_bytes(),
            page_number: None,
            width: None,
            height: None,
        }
    }

    pub fn extracted_images(images: Vec<ExtractedImage>) -> Vec<Self> {
        images
            .into_iter()
            .map(|image| Self {
                name: image.name,
                mime_type: image.mime_type,
                bytes: image.bytes,
                page_number: Some(image.page_number),
                width: Some(image.width),
                height: Some(image.height),
            })
            .collect()
    }

    pub fn rendered_pages(pages: Vec<RenderedPage>) -> Vec<Self> {
        pages
            .into_iter()
            .map(|page| Self {
                name: page.name,
                mime_type: "image/png".to_owned(),
                bytes: page.bytes,
                page_number: Some(page.page_number),
                width: Some(page.width),
                height: Some(page.height),
            })
            .collect()
    }

    pub fn zip_archive(name: String, bytes: Vec<u8>) -> Self {
        Self {
            name,
            mime_type: "application/zip".to_owned(),
            bytes,
            page_number: None,
            width: None,
            height: None,
        }
    }

    pub fn pem_certificate(bytes: Vec<u8>) -> Self {
        Self {
            name: "signer-certificate.pem".to_owned(),
            mime_type: "application/x-pem-file".to_owned(),
            bytes,
            page_number: None,
            width: None,
            height: None,
        }
    }
}
