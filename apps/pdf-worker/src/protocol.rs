use pdf_engine::{
    CompressOptions, DocumentInfo, ExtractedImage, ImagesToPdfOptions, MetadataUpdate,
    PageNumberOptions, PageRange, PdfRect, RedactionRegion, WatermarkOptions,
};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;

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
            })
            .collect()
    }

    pub fn extracted_text(text: String) -> Self {
        Self {
            name: "extract-text.txt".to_owned(),
            mime_type: "text/plain;charset=utf-8".to_owned(),
            bytes: text.into_bytes(),
        }
    }

    pub fn extracted_images(images: Vec<ExtractedImage>) -> Vec<Self> {
        images
            .into_iter()
            .map(|image| Self {
                name: image.name,
                mime_type: image.mime_type,
                bytes: image.bytes,
            })
            .collect()
    }
}
