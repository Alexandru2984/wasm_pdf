use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct PdfOperationReport {
    pub operation: PdfOperation,
    pub status: OperationStatus,
    pub duration_ms: f64,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfOperation {
    Merge,
    Split,
    Crop,
    Flatten,
    Rotate,
    ExtractText,
    Watermark,
    Compress,
    DeletePages,
    ImagesToPdf,
    PageNumbers,
    UpdateMetadata,
    ExtractImages,
    RenderPages,
    Encrypt,
    Decrypt,
    VerifySignatures,
    BundleZip,
    Annotate,
    FillForm,
    ValidatePdfA,
    PdfA,
    Compare,
    Nup,
    SetBookmarks,
    Ocr,
    Reorder,
    Redact,
    Sign,
}

impl PdfOperation {
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Split => "split",
            Self::Crop => "crop",
            Self::Flatten => "flatten",
            Self::Rotate => "rotate",
            Self::ExtractText => "extract_text",
            Self::Watermark => "watermark",
            Self::Compress => "compress",
            Self::DeletePages => "delete_pages",
            Self::ImagesToPdf => "images_to_pdf",
            Self::PageNumbers => "page_numbers",
            Self::UpdateMetadata => "update_metadata",
            Self::ExtractImages => "extract_images",
            Self::RenderPages => "render_pages",
            Self::Encrypt => "encrypt",
            Self::Decrypt => "decrypt",
            Self::VerifySignatures => "verify_signatures",
            Self::BundleZip => "bundle_zip",
            Self::Annotate => "annotate",
            Self::FillForm => "fill_form",
            Self::ValidatePdfA => "validate_pdf_a",
            Self::PdfA => "pdf_a",
            Self::Compare => "compare",
            Self::Nup => "nup",
            Self::SetBookmarks => "set_bookmarks",
            Self::Ocr => "ocr",
            Self::Reorder => "reorder",
            Self::Redact => "redact",
            Self::Sign => "sign",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Success,
    Error,
}

impl OperationStatus {
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Error => "error",
        }
    }
}

impl PdfOperationReport {
    pub fn valid_duration(&self) -> bool {
        self.duration_ms.is_finite() && (0.0..=86_400_000.0).contains(&self.duration_ms)
    }

    pub fn duration_seconds(&self) -> f64 {
        self.duration_ms / 1_000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_labels_and_duration_bounds() {
        assert!(
            serde_json::from_str::<PdfOperationReport>(
                r#"{"operation":"arbitrary","status":"success","duration_ms":0}"#
            )
            .is_err()
        );
        let mut report = serde_json::from_str::<PdfOperationReport>(
            r#"{"operation":"ocr","status":"success","duration_ms":86400000}"#,
        )
        .unwrap();
        assert!(report.valid_duration());
        report.duration_ms += 1.0;
        assert!(!report.valid_duration());
        report.duration_ms = f64::NAN;
        assert!(!report.valid_duration());
    }
}
