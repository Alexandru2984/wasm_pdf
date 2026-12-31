use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use js_sys::{Array, Object, Reflect, Uint8Array};
use serde::{Deserialize, Serialize};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{File, MessageEvent, Worker, WorkerOptions, WorkerType};
use yew::Callback;

const PROTOCOL_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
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
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Split => "split",
            Self::Rotate => "rotate",
            Self::Reorder => "reorder",
            Self::Crop => "crop",
            Self::Watermark => "watermark",
            Self::ExtractText => "extract_text",
            Self::Flatten => "flatten",
            Self::Compress => "compress",
            Self::DeletePages => "delete_pages",
            Self::ImagesToPdf => "images_to_pdf",
            Self::PageNumbers => "page_numbers",
            Self::UpdateMetadata => "update_metadata",
            Self::Redact => "redact",
            Self::ExtractImages => "extract_images",
            Self::RenderPages => "render_pages",
            Self::Encrypt => "encrypt",
            Self::Decrypt => "decrypt",
            Self::Sign => "sign",
            Self::VerifySignatures => "verify_signatures",
            Self::BundleZip => "bundle_zip",
            Self::Annotate => "annotate",
            Self::InspectForms => "inspect_forms",
            Self::FillForm => "fill_form",
            Self::PdfA => "pdf_a",
            Self::ValidatePdfA => "validate_pdf_a",
            Self::Compare => "compare",
            Self::Nup => "nup",
            Self::SetBookmarks => "set_bookmarks",
            Self::Ocr => "ocr",
            Self::Inspect => "inspect",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label {
            "merge" => Self::Merge,
            "split" => Self::Split,
            "rotate" => Self::Rotate,
            "reorder" => Self::Reorder,
            "crop" => Self::Crop,
            "watermark" => Self::Watermark,
            "extract_text" => Self::ExtractText,
            "flatten" => Self::Flatten,
            "compress" => Self::Compress,
            "delete_pages" => Self::DeletePages,
            "images_to_pdf" => Self::ImagesToPdf,
            "page_numbers" => Self::PageNumbers,
            "update_metadata" => Self::UpdateMetadata,
            "redact" => Self::Redact,
            "extract_images" => Self::ExtractImages,
            "render_pages" => Self::RenderPages,
            "encrypt" => Self::Encrypt,
            "decrypt" => Self::Decrypt,
            "sign" => Self::Sign,
            "verify_signatures" => Self::VerifySignatures,
            "bundle_zip" => Self::BundleZip,
            "annotate" => Self::Annotate,
            "inspect_forms" => Self::InspectForms,
            "fill_form" => Self::FillForm,
            "pdf_a" => Self::PdfA,
            "validate_pdf_a" => Self::ValidatePdfA,
            "compare" => Self::Compare,
            "nup" => Self::Nup,
            "set_bookmarks" => Self::SetBookmarks,
            "ocr" => Self::Ocr,
            "inspect" => Self::Inspect,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageRange {
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct PdfRect {
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
    pub top: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RedactionRegion {
    pub page: u32,
    pub rectangle: PdfRect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkOptions {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub font_size: f32,
    pub rotation_degrees: f32,
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CompressOptions {
    pub strip_metadata: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ImagePageSize {
    #[default]
    FitA4,
    FitLetter,
    Original,
}

impl ImagePageSize {
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::FitA4 => "fit_a4",
            Self::FitLetter => "fit_letter",
            Self::Original => "original",
        }
    }

    pub fn from_label(value: &str) -> Self {
        match value {
            "fit_letter" => Self::FitLetter,
            "original" => Self::Original,
            _ => Self::FitA4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImagesToPdfOptions {
    pub page_size: ImagePageSize,
    pub margin_pt: f32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PageNumberPosition {
    #[default]
    BottomCenter,
    BottomRight,
    BottomLeft,
    TopCenter,
    TopRight,
    TopLeft,
}

impl PageNumberPosition {
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::BottomCenter => "bottom_center",
            Self::BottomRight => "bottom_right",
            Self::BottomLeft => "bottom_left",
            Self::TopCenter => "top_center",
            Self::TopRight => "top_right",
            Self::TopLeft => "top_left",
        }
    }

    pub fn from_label(value: &str) -> Self {
        match value {
            "bottom_right" => Self::BottomRight,
            "bottom_left" => Self::BottomLeft,
            "top_center" => Self::TopCenter,
            "top_right" => Self::TopRight,
            "top_left" => Self::TopLeft,
            _ => Self::BottomCenter,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageNumberOptions {
    pub template: String,
    pub position: PageNumberPosition,
    pub start_number: u32,
    pub font_size: f32,
    pub margin_pt: f32,
    pub opacity: f32,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MetadataUpdate {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
    pub creator: String,
    pub producer: String,
    pub clear_xmp: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PageInfo {
    pub number: u32,
    pub width: f32,
    pub height: f32,
    pub media_box: PdfRect,
    pub crop_box: Option<PdfRect>,
    pub rotation: i64,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
pub struct DocumentMetadata {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderOptions {
    pub dpi: f32,
    pub max_dimension_px: Option<u32>,
    pub transparent_background: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct PdfPermissions {
    pub allow_print: bool,
    pub allow_high_quality_print: bool,
    pub allow_copy: bool,
    pub allow_modify: bool,
    pub allow_annotate: bool,
    pub allow_fill_forms: bool,
    pub allow_assemble: bool,
}

impl Default for PdfPermissions {
    fn default() -> Self {
        Self {
            allow_print: true,
            allow_high_quality_print: true,
            allow_copy: false,
            allow_modify: false,
            allow_annotate: false,
            allow_fill_forms: true,
            allow_assemble: false,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EncryptOptions {
    pub user_password: String,
    pub owner_password: String,
    pub permissions: PdfPermissions,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisibleSignatureStamp {
    pub page: u32,
    pub rectangle: PdfRect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignOptions {
    pub signer_name: String,
    pub organization: Option<String>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub contact_info: Option<String>,
    pub private_key_pem: Option<String>,
    pub certificate_pem: Option<String>,
    pub visible_stamp: Option<VisibleSignatureStamp>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct CertificateSummary {
    pub subject: String,
    pub issuer: String,
    pub serial_hex: String,
    pub not_before: String,
    pub not_after: String,
    pub sha256_fingerprint: String,
    pub is_self_signed: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct VerifiedSignature {
    pub field_name: String,
    pub filter: Option<String>,
    pub sub_filter: Option<String>,
    pub claimed_name: Option<String>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub signing_time: Option<String>,
    pub algorithm: String,
    pub byte_range: Option<[usize; 4]>,
    pub byte_range_valid: bool,
    pub covers_whole_document: bool,
    pub integrity_valid: bool,
    pub chain_valid: bool,
    pub trusted_by_root: bool,
    pub chain_subjects: Vec<String>,
    pub certificate: Option<CertificateSummary>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct SignatureVerificationReport {
    pub signature_count: usize,
    pub all_intact: bool,
    pub signatures: Vec<VerifiedSignature>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnnotationItem {
    Text {
        page: u32,
        x: f32,
        y: f32,
        text: String,
        font_size: f32,
        color: [f32; 3],
        opacity: f32,
    },
    Highlight {
        page: u32,
        rectangle: PdfRect,
        color: [f32; 3],
        opacity: f32,
    },
    Rectangle {
        page: u32,
        rectangle: PdfRect,
        stroke_color: [f32; 3],
        fill_color: Option<[f32; 3]>,
        line_width: f32,
        opacity: f32,
    },
    Freehand {
        page: u32,
        points: Vec<[f32; 2]>,
        stroke_color: [f32; 3],
        line_width: f32,
        opacity: f32,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FormFieldType {
    Text,
    Checkbox,
    Choice,
    Signature,
    Other,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct FormFieldInfo {
    pub name: String,
    pub field_type: FormFieldType,
    pub value: String,
    pub tooltip: Option<String>,
    pub options: Vec<String>,
    pub page_number: Option<u32>,
    pub read_only: bool,
    pub multiline: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct FormFillOptions {
    pub values: BTreeMap<String, String>,
    pub flatten: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct PdfACheckItem {
    pub id: String,
    pub label: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct PdfAValidationReport {
    pub compliant: bool,
    pub conformance: String,
    pub checks: Vec<PdfACheckItem>,
    pub unembedded_fonts: Vec<String>,
    pub summary: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PdfAConvertOptions {
    pub title: Option<String>,
    pub author: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct CompareOptions {
    pub dpi: f32,
    pub threshold: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct NupOptions {
    pub columns: u8,
    pub rows: u8,
    pub width: f32,
    pub height: f32,
    pub margin: f32,
    pub gap: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BookmarkEntry {
    pub title: String,
    pub page: u32,
    pub depth: u8,
}

/// Visual difference metrics for one page index.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct ComparePageSummary {
    pub page_number: u32,
    pub present_in_first: bool,
    pub present_in_second: bool,
    pub dimensions_changed: bool,
    pub width: u32,
    pub height: u32,
    pub changed_pixels: u64,
    pub total_pixels: u64,
    pub diff_percent: f64,
    pub identical: bool,
}

/// Aggregate visual comparison report across two PDFs.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CompareReport {
    pub page_count_a: u32,
    pub page_count_b: u32,
    pub compared_pages: u32,
    pub identical_pages: u32,
    pub changed_pages: u32,
    pub overall_diff_percent: f64,
    pub all_identical: bool,
    pub pages: Vec<ComparePageSummary>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrLanguage {
    Eng,
    #[default]
    Ron,
    RonEng,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct OcrOptions {
    pub language: OcrLanguage,
    pub dpi: f32,
    pub searchable_pdf: bool,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            language: OcrLanguage::Ron,
            dpi: 200.0,
            searchable_pdf: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum OcrLayerStatus {
    Added,
    TextOnly,
    ExistingText,
    UnreadableText,
    Empty,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OcrPageSummary {
    pub page_number: u32,
    pub confidence: f32,
    pub recognized_lines: usize,
    pub layer: OcrLayerStatus,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OcrReport {
    pub pages: Vec<OcrPageSummary>,
    pub replaced_characters: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DocumentInfo {
    pub pdf_version: String,
    pub page_count: u32,
    pub file_size_bytes: usize,
    #[serde(default)]
    pub encrypted: bool,
    pub has_acroform: bool,
    pub widget_count: usize,
    pub pages: Vec<PageInfo>,
    pub metadata: DocumentMetadata,
}

pub enum WorkerRequest {
    Merge {
        request_id: String,
        documents: Vec<Uint8Array>,
    },
    Split {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
    },
    Rotate {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
        angle_degrees: i16,
    },
    Reorder {
        request_id: String,
        document: Uint8Array,
        order: Vec<u32>,
    },
    Crop {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
        rectangle: PdfRect,
    },
    Watermark {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
        options: WatermarkOptions,
    },
    ExtractText {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
        index_pages: bool,
    },
    Flatten {
        request_id: String,
        document: Uint8Array,
    },
    Compress {
        request_id: String,
        document: Uint8Array,
        options: CompressOptions,
    },
    DeletePages {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
    },
    ImagesToPdf {
        request_id: String,
        images: Vec<Uint8Array>,
        options: ImagesToPdfOptions,
    },
    PageNumbers {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
        options: PageNumberOptions,
    },
    UpdateMetadata {
        request_id: String,
        document: Uint8Array,
        update: MetadataUpdate,
    },
    Redact {
        request_id: String,
        document: Uint8Array,
        regions: Vec<RedactionRegion>,
    },
    ExtractImages {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
    },
    RenderPages {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
        options: RenderOptions,
    },
    Encrypt {
        request_id: String,
        document: Uint8Array,
        options: EncryptOptions,
    },
    Decrypt {
        request_id: String,
        document: Uint8Array,
        password: String,
    },
    Sign {
        request_id: String,
        document: Uint8Array,
        options: SignOptions,
    },
    VerifySignatures {
        request_id: String,
        document: Uint8Array,
        trusted_roots_pem: Option<String>,
    },
    BundleZip {
        request_id: String,
        archive_name: String,
        files: Vec<(String, Uint8Array)>,
    },
    Annotate {
        request_id: String,
        document: Uint8Array,
        annotations: Vec<AnnotationItem>,
    },
    InspectForms {
        request_id: String,
        document: Uint8Array,
    },
    FillForm {
        request_id: String,
        document: Uint8Array,
        options: FormFillOptions,
    },
    PdfA {
        request_id: String,
        document: Uint8Array,
        options: PdfAConvertOptions,
    },
    ValidatePdfA {
        request_id: String,
        document: Uint8Array,
    },
    Compare {
        request_id: String,
        documents: Vec<Uint8Array>,
        options: CompareOptions,
    },
    Nup {
        request_id: String,
        document: Uint8Array,
        options: NupOptions,
    },
    SetBookmarks {
        request_id: String,
        document: Uint8Array,
        entries: Vec<BookmarkEntry>,
    },
    Ocr {
        request_id: String,
        document: Uint8Array,
        ranges: Vec<PageRange>,
        options: OcrOptions,
    },
    Inspect {
        request_id: String,
        document: Uint8Array,
    },
}

impl WorkerRequest {
    fn request_id(&self) -> &str {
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
            | Self::Ocr { request_id, .. }
            | Self::Inspect { request_id, .. } => request_id,
        }
    }

    const fn operation_label(&self) -> &'static str {
        match self {
            Self::Merge { .. } => "merge",
            Self::Split { .. } => "split",
            Self::Rotate { .. } => "rotate",
            Self::Reorder { .. } => "reorder",
            Self::Crop { .. } => "crop",
            Self::Watermark { .. } => "watermark",
            Self::ExtractText { .. } => "extract_text",
            Self::Flatten { .. } => "flatten",
            Self::Compress { .. } => "compress",
            Self::DeletePages { .. } => "delete_pages",
            Self::ImagesToPdf { .. } => "images_to_pdf",
            Self::PageNumbers { .. } => "page_numbers",
            Self::UpdateMetadata { .. } => "update_metadata",
            Self::Redact { .. } => "redact",
            Self::ExtractImages { .. } => "extract_images",
            Self::RenderPages { .. } => "render_pages",
            Self::Encrypt { .. } => "encrypt",
            Self::Decrypt { .. } => "decrypt",
            Self::Sign { .. } => "sign",
            Self::VerifySignatures { .. } => "verify_signatures",
            Self::BundleZip { .. } => "bundle_zip",
            Self::Annotate { .. } => "annotate",
            Self::InspectForms { .. } => "inspect_forms",
            Self::FillForm { .. } => "fill_form",
            Self::PdfA { .. } => "pdf_a",
            Self::ValidatePdfA { .. } => "validate_pdf_a",
            Self::Compare { .. } => "compare",
            Self::Nup { .. } => "nup",
            Self::SetBookmarks { .. } => "set_bookmarks",
            Self::Ocr { .. } => "ocr",
            Self::Inspect { .. } => "inspect",
        }
    }
}

pub struct OperationOptions {
    pub ranges: Vec<PageRange>,
    pub angle_degrees: i16,
    pub order: Vec<u32>,
    pub rectangle: Option<PdfRect>,
    pub watermark: Option<WatermarkOptions>,
    pub compress: CompressOptions,
    pub images_to_pdf: Option<ImagesToPdfOptions>,
    pub page_numbers: Option<PageNumberOptions>,
    pub metadata: Option<MetadataUpdate>,
    pub redactions: Vec<RedactionRegion>,
    pub render: Option<RenderOptions>,
    pub encrypt: Option<EncryptOptions>,
    pub decrypt_password: Option<String>,
    pub sign: Option<SignOptions>,
    pub trusted_roots_pem: Option<String>,
    pub annotations: Vec<AnnotationItem>,
    pub form_fill: Option<FormFillOptions>,
    pub pdfa: Option<PdfAConvertOptions>,
    pub compare: Option<CompareOptions>,
    pub nup: Option<NupOptions>,
    pub bookmarks: Vec<BookmarkEntry>,
    pub ocr: Option<OcrOptions>,
}

#[derive(Debug)]
pub enum WorkerResponse {
    Success {
        operation: Operation,
        files: Vec<WorkerFile>,
        duration_ms: u64,
    },
    Inspected {
        info: DocumentInfo,
    },
    Verified {
        report: SignatureVerificationReport,
        duration_ms: u64,
    },
    FormsInspected {
        fields: Vec<FormFieldInfo>,
    },
    PdfAConverted {
        files: Vec<WorkerFile>,
        report: PdfAValidationReport,
        duration_ms: u64,
    },
    PdfAValidated {
        report: PdfAValidationReport,
        duration_ms: u64,
    },
    Compared {
        files: Vec<WorkerFile>,
        report: CompareReport,
        duration_ms: u64,
    },
    OcrCompleted {
        files: Vec<WorkerFile>,
        report: OcrReport,
        duration_ms: u64,
    },
    Error {
        operation: Operation,
        message: String,
        duration_ms: u64,
    },
}

/// Output file returned directly as a JS `Uint8Array` view without copying its
/// bytes into frontend WASM linear memory.
#[derive(Debug)]
pub struct WorkerFile {
    pub name: String,
    pub mime_type: String,
    pub bytes: Uint8Array,
    pub size_bytes: u32,
    pub page_number: Option<u32>,
}

type PendingMap = Rc<RefCell<HashMap<String, Callback<Result<WorkerResponse, String>>>>>;

struct PersistentWorker {
    worker: Worker,
    pending: PendingMap,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_error: Closure<dyn FnMut(JsValue)>,
}

impl Drop for PersistentWorker {
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.terminate();
    }
}

thread_local! {
    static WORKER_SLOT: RefCell<Option<PersistentWorker>> = const { RefCell::new(None) };
}

/// Lazily initializes the persistent Web Worker so WASM downloads and compiles
/// in the background before the user starts their first PDF operation.
pub fn warm_up() {
    let _ = ensure_worker();
}

pub async fn read_request(
    operation: Operation,
    files: Vec<File>,
    options: OperationOptions,
) -> Result<WorkerRequest, String> {
    let mut buffers = Vec::with_capacity(files.len());
    for file in files {
        let buffer = JsFuture::from(file.array_buffer())
            .await
            .map_err(|error| format!("Nu am putut citi {}: {error:?}", file.name()))?;
        buffers.push(Uint8Array::new(&buffer));
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    match operation {
        Operation::Merge => Ok(WorkerRequest::Merge {
            request_id,
            documents: buffers,
        }),
        Operation::Compare => {
            if buffers.len() != 2 {
                return Err("Selectează exact două PDF-uri.".to_owned());
            }
            Ok(WorkerRequest::Compare {
                request_id,
                documents: buffers,
                options: options.compare.ok_or("Opțiunile de comparație lipsesc.")?,
            })
        }
        Operation::ImagesToPdf => Ok(WorkerRequest::ImagesToPdf {
            request_id,
            images: buffers,
            options: options
                .images_to_pdf
                .ok_or("Opțiunile pentru imagini lipsesc.")?,
        }),
        other => {
            let document = buffers.into_iter().next().ok_or("Fișierul lipsește.")?;
            build_single_request(other, request_id, document, options)
        }
    }
}

fn build_single_request(
    operation: Operation,
    request_id: String,
    document: Uint8Array,
    options: OperationOptions,
) -> Result<WorkerRequest, String> {
    match operation {
        Operation::Split => Ok(WorkerRequest::Split {
            request_id,
            document,
            ranges: options.ranges,
        }),
        Operation::Rotate => Ok(WorkerRequest::Rotate {
            request_id,
            document,
            ranges: options.ranges,
            angle_degrees: options.angle_degrees,
        }),
        Operation::Reorder => Ok(WorkerRequest::Reorder {
            request_id,
            document,
            order: options.order,
        }),
        Operation::Crop => Ok(WorkerRequest::Crop {
            request_id,
            document,
            ranges: options.ranges,
            rectangle: options
                .rectangle
                .ok_or("Dreptunghiul de decupare lipsește.")?,
        }),
        Operation::Watermark => Ok(WorkerRequest::Watermark {
            request_id,
            document,
            ranges: options.ranges,
            options: options
                .watermark
                .ok_or("Configurația watermark lipsește.")?,
        }),
        Operation::ExtractText => Ok(WorkerRequest::ExtractText {
            request_id,
            document,
            ranges: options.ranges,
            index_pages: false,
        }),
        Operation::ExtractImages => Ok(WorkerRequest::ExtractImages {
            request_id,
            document,
            ranges: options.ranges,
        }),
        Operation::Flatten => Ok(WorkerRequest::Flatten {
            request_id,
            document,
        }),
        Operation::Compress => Ok(WorkerRequest::Compress {
            request_id,
            document,
            options: options.compress,
        }),
        Operation::DeletePages => Ok(WorkerRequest::DeletePages {
            request_id,
            document,
            ranges: options.ranges,
        }),
        Operation::PageNumbers => Ok(WorkerRequest::PageNumbers {
            request_id,
            document,
            ranges: options.ranges,
            options: options
                .page_numbers
                .ok_or("Opțiunile de numerotare lipsesc.")?,
        }),
        Operation::UpdateMetadata => Ok(WorkerRequest::UpdateMetadata {
            request_id,
            document,
            update: options.metadata.ok_or("Metadatele lipsesc.")?,
        }),
        Operation::Redact => Ok(WorkerRequest::Redact {
            request_id,
            document,
            regions: options.redactions,
        }),
        other => build_security_or_render_request(other, request_id, document, options),
    }
}

fn build_security_or_render_request(
    operation: Operation,
    request_id: String,
    document: Uint8Array,
    options: OperationOptions,
) -> Result<WorkerRequest, String> {
    match operation {
        Operation::RenderPages => Ok(WorkerRequest::RenderPages {
            request_id,
            document,
            ranges: options.ranges,
            options: options.render.ok_or("Opțiunile de randare lipsesc.")?,
        }),
        Operation::Encrypt => Ok(WorkerRequest::Encrypt {
            request_id,
            document,
            options: options.encrypt.ok_or("Opțiunile de criptare lipsesc.")?,
        }),
        Operation::Decrypt => Ok(WorkerRequest::Decrypt {
            request_id,
            document,
            password: options
                .decrypt_password
                .ok_or("Parola de decriptare lipsește.")?,
        }),
        Operation::Sign => Ok(WorkerRequest::Sign {
            request_id,
            document,
            options: options.sign.ok_or("Opțiunile de semnare lipsesc.")?,
        }),
        Operation::VerifySignatures => Ok(WorkerRequest::VerifySignatures {
            request_id,
            document,
            trusted_roots_pem: options.trusted_roots_pem,
        }),
        Operation::Annotate => Ok(WorkerRequest::Annotate {
            request_id,
            document,
            annotations: options.annotations,
        }),
        Operation::InspectForms => Ok(WorkerRequest::InspectForms {
            request_id,
            document,
        }),
        Operation::FillForm => Ok(WorkerRequest::FillForm {
            request_id,
            document,
            options: options.form_fill.ok_or("Valorile formularului lipsesc.")?,
        }),
        Operation::PdfA => Ok(WorkerRequest::PdfA {
            request_id,
            document,
            options: options.pdfa.unwrap_or_default(),
        }),
        Operation::ValidatePdfA => Ok(WorkerRequest::ValidatePdfA {
            request_id,
            document,
        }),
        Operation::Nup => Ok(WorkerRequest::Nup {
            request_id,
            document,
            options: options.nup.ok_or("Opțiunile N-Up lipsesc.")?,
        }),
        Operation::SetBookmarks => Ok(WorkerRequest::SetBookmarks {
            request_id,
            document,
            entries: options.bookmarks,
        }),
        Operation::Ocr => Ok(WorkerRequest::Ocr {
            request_id,
            document,
            ranges: options.ranges,
            options: options.ocr.unwrap_or_default(),
        }),
        Operation::Inspect => Ok(WorkerRequest::Inspect {
            request_id,
            document,
        }),
        _ => Err("Operația nu este suportată.".to_owned()),
    }
}

pub async fn read_inspect_request(file: File) -> Result<WorkerRequest, String> {
    let buffer = JsFuture::from(file.array_buffer())
        .await
        .map_err(|error| format!("Nu am putut citi {}: {error:?}", file.name()))?;
    Ok(WorkerRequest::Inspect {
        request_id: uuid::Uuid::new_v4().to_string(),
        document: Uint8Array::new(&buffer),
    })
}

pub async fn read_inspect_forms_request(file: File) -> Result<WorkerRequest, String> {
    let buffer = JsFuture::from(file.array_buffer())
        .await
        .map_err(|error| format!("Nu am putut citi {}: {error:?}", file.name()))?;
    Ok(WorkerRequest::InspectForms {
        request_id: uuid::Uuid::new_v4().to_string(),
        document: Uint8Array::new(&buffer),
    })
}

pub async fn read_render_preview_request(
    file: File,
    ranges: Vec<PageRange>,
    max_dimension_px: u32,
) -> Result<WorkerRequest, String> {
    let buffer = JsFuture::from(file.array_buffer())
        .await
        .map_err(|error| format!("Nu am putut citi {}: {error:?}", file.name()))?;
    Ok(WorkerRequest::RenderPages {
        request_id: uuid::Uuid::new_v4().to_string(),
        document: Uint8Array::new(&buffer),
        ranges,
        options: RenderOptions {
            dpi: 110.0,
            max_dimension_px: Some(max_dimension_px),
            transparent_background: false,
        },
    })
}

pub async fn read_zip_request(
    archive_name: String,
    files: Vec<File>,
) -> Result<WorkerRequest, String> {
    let mut items = Vec::with_capacity(files.len());
    for file in files {
        let name = file.name();
        let buffer = JsFuture::from(file.array_buffer())
            .await
            .map_err(|error| format!("Nu am putut citi {name}: {error:?}"))?;
        items.push((name, Uint8Array::new(&buffer)));
    }
    Ok(WorkerRequest::BundleZip {
        request_id: uuid::Uuid::new_v4().to_string(),
        archive_name,
        files: items,
    })
}

pub fn dispatch(
    request: WorkerRequest,
    callback: Callback<Result<WorkerResponse, String>>,
) -> Result<(), String> {
    ensure_worker()?;
    let request_id = request.request_id().to_owned();
    let (message, transfer) = request.into_js_message()?;

    WORKER_SLOT.with(|slot| {
        let borrow = slot.borrow();
        let Some(handle) = borrow.as_ref() else {
            return Err("Web Worker-ul nu este inițializat.".to_owned());
        };
        handle
            .pending
            .borrow_mut()
            .insert(request_id.clone(), callback);
        if let Err(error) = handle
            .worker
            .post_message_with_transfer(&message, &transfer)
        {
            handle.pending.borrow_mut().remove(&request_id);
            return Err(format!(
                "Nu am putut trimite documentul la worker: {error:?}"
            ));
        }
        Ok(())
    })
}

fn ensure_worker() -> Result<(), String> {
    WORKER_SLOT.with(|slot| {
        if slot.borrow().is_some() {
            return Ok(());
        }
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let worker = Worker::new_with_options("/assets/pdf-worker/worker.js", &options)
            .map_err(|error| format!("Nu am putut porni Web Worker-ul: {error:?}"))?;

        let pending: PendingMap = Rc::new(RefCell::new(HashMap::new()));
        let message_pending = Rc::clone(&pending);
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let data = event.data();
            let request_id = get_string(&data, "request_id").unwrap_or_default();
            let callback = {
                let mut map = message_pending.borrow_mut();
                if let Some(cb) = map.remove(&request_id) {
                    Some(cb)
                } else if map.len() == 1 {
                    let only_key = map.keys().next().cloned();
                    only_key.and_then(|key| map.remove(&key))
                } else {
                    None
                }
            };
            if let Some(callback) = callback {
                callback.emit(parse_worker_response(&data));
            }
        });
        worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));

        let error_pending = Rc::clone(&pending);
        let on_error = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
            let callbacks = {
                let mut map = error_pending.borrow_mut();
                map.drain().map(|(_, cb)| cb).collect::<Vec<_>>()
            };
            WORKER_SLOT.with(|slot| {
                let _ = slot.borrow_mut().take();
            });
            let message = format!("Worker-ul PDF a eșuat: {event:?}");
            for callback in callbacks {
                callback.emit(Err(message.clone()));
            }
        });
        worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));

        *slot.borrow_mut() = Some(PersistentWorker {
            worker,
            pending,
            _on_message: on_message,
            _on_error: on_error,
        });
        Ok(())
    })
}

fn parse_worker_response(data: &JsValue) -> Result<WorkerResponse, String> {
    let status = get_string(data, "status")
        .ok_or_else(|| "Răspuns invalid de la worker: lipsește status.".to_owned())?;
    let operation = get_string(data, "operation")
        .map_or(Operation::Unknown, |label| Operation::from_label(&label));
    let duration_ms = get_u64(data, "duration_ms").unwrap_or(0);

    match status.as_str() {
        "success" => Ok(WorkerResponse::Success {
            operation,
            files: parse_worker_files(data)?,
            duration_ms,
        }),
        "inspected" => {
            let info_value = Reflect::get(data, &JsValue::from_str("info"))
                .map_err(|error| format!("Răspuns inspect invalid: {error:?}"))?;
            let info = serde_wasm_bindgen::from_value::<DocumentInfo>(info_value)
                .map_err(|error| format!("Metadate PDF invalide: {error}"))?;
            Ok(WorkerResponse::Inspected { info })
        }
        "verified" => {
            let report_value = Reflect::get(data, &JsValue::from_str("report"))
                .map_err(|error| format!("Răspuns verificare invalid: {error:?}"))?;
            let report =
                serde_wasm_bindgen::from_value::<SignatureVerificationReport>(report_value)
                    .map_err(|error| format!("Raport semnături invalid: {error}"))?;
            Ok(WorkerResponse::Verified {
                report,
                duration_ms,
            })
        }
        "forms_inspected" => {
            let fields_value = Reflect::get(data, &JsValue::from_str("fields"))
                .map_err(|error| format!("Răspuns formulare invalid: {error:?}"))?;
            let fields = serde_wasm_bindgen::from_value::<Vec<FormFieldInfo>>(fields_value)
                .map_err(|error| format!("Câmpuri formular invalide: {error}"))?;
            Ok(WorkerResponse::FormsInspected { fields })
        }
        "pdf_a_converted" => {
            let report_value = Reflect::get(data, &JsValue::from_str("report"))
                .map_err(|error| format!("Raport PDF/A lipsă: {error:?}"))?;
            let report = serde_wasm_bindgen::from_value::<PdfAValidationReport>(report_value)
                .map_err(|error| format!("Raport PDF/A invalid: {error}"))?;
            Ok(WorkerResponse::PdfAConverted {
                files: parse_worker_files(data)?,
                report,
                duration_ms,
            })
        }
        "pdf_a_validated" => {
            let report_value = Reflect::get(data, &JsValue::from_str("report"))
                .map_err(|error| format!("Raport validare PDF/A lipsă: {error:?}"))?;
            let report = serde_wasm_bindgen::from_value::<PdfAValidationReport>(report_value)
                .map_err(|error| format!("Raport validare PDF/A invalid: {error}"))?;
            Ok(WorkerResponse::PdfAValidated {
                report,
                duration_ms,
            })
        }
        "compared" => {
            let report_value = Reflect::get(data, &JsValue::from_str("report"))
                .map_err(|error| format!("Raport comparație lipsă: {error:?}"))?;
            let report = serde_wasm_bindgen::from_value::<CompareReport>(report_value)
                .map_err(|error| format!("Raport comparație invalid: {error}"))?;
            Ok(WorkerResponse::Compared {
                files: parse_worker_files(data)?,
                report,
                duration_ms,
            })
        }
        "ocr_completed" => {
            let report_value = Reflect::get(data, &JsValue::from_str("report"))
                .map_err(|error| format!("Raport OCR lipsă: {error:?}"))?;
            let report = serde_wasm_bindgen::from_value::<OcrReport>(report_value)
                .map_err(|error| format!("Raport OCR invalid: {error}"))?;
            Ok(WorkerResponse::OcrCompleted {
                files: parse_worker_files(data)?,
                report,
                duration_ms,
            })
        }
        "error" => {
            let message =
                get_string(data, "message").unwrap_or_else(|| "Procesarea PDF a eșuat.".to_owned());
            Ok(WorkerResponse::Error {
                operation,
                message,
                duration_ms,
            })
        }
        other => Err(format!("Status necunoscut de la worker: {other}")),
    }
}

fn parse_worker_files(data: &JsValue) -> Result<Vec<WorkerFile>, String> {
    let files_value = Reflect::get(data, &JsValue::from_str("files"))
        .map_err(|error| format!("Răspuns invalid de la worker: {error:?}"))?;
    let files_array = Array::from(&files_value);
    let mut files = Vec::with_capacity(files_array.length() as usize);
    for item in files_array.iter() {
        let name =
            get_string(&item, "name").ok_or_else(|| "Fișierul returnat nu are nume.".to_owned())?;
        let mime_type =
            get_string(&item, "mime_type").unwrap_or_else(|| "application/pdf".to_owned());
        let raw_bytes = Reflect::get(&item, &JsValue::from_str("bytes"))
            .map_err(|error| format!("Fișierul returnat nu conține bytes: {error:?}"))?;
        let bytes = raw_bytes
            .dyn_into::<Uint8Array>()
            .map_err(|_| "Fișierul returnat nu are un buffer Uint8Array valid.".to_owned())?;
        let size_bytes = bytes.byte_length();
        let page_number = get_u64(&item, "page_number").and_then(|n| u32::try_from(n).ok());
        files.push(WorkerFile {
            name,
            mime_type,
            bytes,
            size_bytes,
            page_number,
        });
    }
    Ok(files)
}

fn get_string(object: &JsValue, key: &str) -> Option<String> {
    Reflect::get(object, &JsValue::from_str(key))
        .ok()
        .and_then(|value| value.as_string())
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn get_u64(object: &JsValue, key: &str) -> Option<u64> {
    let number = Reflect::get(object, &JsValue::from_str(key))
        .ok()
        .and_then(|value| value.as_f64())?;
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    Some(number.round() as u64)
}

impl WorkerRequest {
    fn into_js_message(self) -> Result<(JsValue, Array), String> {
        let message = Object::new();
        let transfer = Array::new();
        set(&message, "protocol_version", &PROTOCOL_VERSION.into())?;
        set(
            &message,
            "request_id",
            &JsValue::from_str(self.request_id()),
        )?;
        set(
            &message,
            "operation",
            &JsValue::from_str(self.operation_label()),
        )?;

        match self {
            Self::Merge { documents, .. } => {
                attach_buffer_list(&message, &transfer, "documents", documents)?;
            }
            Self::Compare {
                documents, options, ..
            } => {
                attach_buffer_list(&message, &transfer, "documents", documents)?;
                let js_opts = serde_wasm_bindgen::to_value(&options)
                    .map_err(|error| format!("Opțiuni comparație invalide: {error}"))?;
                set(&message, "options", &js_opts)?;
            }
            Self::ImagesToPdf {
                images, options, ..
            } => {
                attach_buffer_list(&message, &transfer, "images", images)?;
                set(&message, "options", &images_options_to_js(options)?.into())?;
            }
            Self::BundleZip {
                archive_name,
                files,
                ..
            } => {
                set(&message, "archive_name", &JsValue::from_str(&archive_name))?;
                attach_zip_entries(&message, &transfer, files)?;
            }
            other => attach_single_document_request(&message, &transfer, other)?,
        }

        Ok((message.into(), transfer))
    }
}

fn attach_single_document_request(
    message: &Object,
    transfer: &Array,
    request: WorkerRequest,
) -> Result<(), String> {
    match request {
        WorkerRequest::Split {
            document, ranges, ..
        }
        | WorkerRequest::ExtractImages {
            document, ranges, ..
        }
        | WorkerRequest::DeletePages {
            document, ranges, ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "ranges", &ranges_to_js(ranges)?.into())
        }
        WorkerRequest::ExtractText {
            document,
            ranges,
            index_pages,
            ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "ranges", &ranges_to_js(ranges)?.into())?;
            set(message, "index_pages", &JsValue::from_bool(index_pages))
        }
        WorkerRequest::Rotate {
            document,
            ranges,
            angle_degrees,
            ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "ranges", &ranges_to_js(ranges)?.into())?;
            set(message, "angle_degrees", &angle_degrees.into())
        }
        WorkerRequest::Reorder {
            document, order, ..
        } => {
            attach_document(message, transfer, &document)?;
            let values = order.into_iter().map(JsValue::from).collect::<Array>();
            set(message, "order", &values.into())
        }
        WorkerRequest::Crop {
            document,
            ranges,
            rectangle,
            ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "ranges", &ranges_to_js(ranges)?.into())?;
            set(message, "rectangle", &rectangle_to_js(rectangle)?.into())
        }
        WorkerRequest::Watermark {
            document,
            ranges,
            options,
            ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "ranges", &ranges_to_js(ranges)?.into())?;
            set(message, "options", &watermark_to_js(&options)?.into())
        }
        WorkerRequest::PageNumbers {
            document,
            ranges,
            options,
            ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "ranges", &ranges_to_js(ranges)?.into())?;
            set(message, "options", &page_numbers_to_js(&options)?.into())
        }
        WorkerRequest::UpdateMetadata {
            document, update, ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "update", &metadata_to_js(&update)?.into())
        }
        WorkerRequest::Redact {
            document, regions, ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "regions", &redactions_to_js(regions)?.into())
        }
        WorkerRequest::Flatten { document, .. } | WorkerRequest::Inspect { document, .. } => {
            attach_document(message, transfer, &document)
        }
        WorkerRequest::Compress {
            document, options, ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "options", &compress_to_js(options)?.into())
        }
        other => attach_extended_document_request(message, transfer, other),
    }
}

fn attach_extended_document_request(
    message: &Object,
    transfer: &Array,
    request: WorkerRequest,
) -> Result<(), String> {
    match request {
        WorkerRequest::RenderPages {
            document,
            ranges,
            options,
            ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "ranges", &ranges_to_js(ranges)?.into())?;
            set(message, "options", &render_options_to_js(options)?.into())
        }
        WorkerRequest::Encrypt {
            document, options, ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "options", &encrypt_options_to_js(&options)?.into())
        }
        WorkerRequest::Decrypt {
            document, password, ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "password", &JsValue::from_str(&password))
        }
        WorkerRequest::Sign {
            document, options, ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "options", &sign_options_to_js(&options)?.into())
        }
        WorkerRequest::VerifySignatures {
            document,
            trusted_roots_pem,
            ..
        } => {
            attach_document(message, transfer, &document)?;
            if let Some(roots) = trusted_roots_pem {
                set(message, "trusted_roots_pem", &JsValue::from_str(&roots))?;
            }
            Ok(())
        }
        WorkerRequest::Annotate {
            document,
            annotations,
            ..
        } => {
            attach_document(message, transfer, &document)?;
            let js_items = serde_wasm_bindgen::to_value(&annotations)
                .map_err(|error| format!("Nu am putut serializa adnotările: {error}"))?;
            set(message, "annotations", &js_items)
        }
        WorkerRequest::InspectForms { document, .. }
        | WorkerRequest::ValidatePdfA { document, .. } => {
            attach_document(message, transfer, &document)
        }
        WorkerRequest::FillForm {
            document, options, ..
        } => {
            attach_document(message, transfer, &document)?;
            let js_opts = serde_wasm_bindgen::to_value(&options)
                .map_err(|error| format!("Nu am putut serializa opțiunile de formular: {error}"))?;
            set(message, "options", &js_opts)
        }
        WorkerRequest::Nup {
            document, options, ..
        } => {
            attach_document(message, transfer, &document)?;
            let js_opts = serde_wasm_bindgen::to_value(&options)
                .map_err(|error| format!("Opțiuni N-Up invalide: {error}"))?;
            set(message, "options", &js_opts)
        }
        WorkerRequest::Ocr {
            document,
            ranges,
            options,
            ..
        } => {
            attach_document(message, transfer, &document)?;
            set(message, "ranges", &ranges_to_js(ranges)?.into())?;
            let js_opts = serde_wasm_bindgen::to_value(&options)
                .map_err(|error| format!("Opțiuni OCR invalide: {error}"))?;
            set(message, "options", &js_opts)
        }
        WorkerRequest::SetBookmarks {
            document, entries, ..
        } => {
            attach_document(message, transfer, &document)?;
            let js_entries = serde_wasm_bindgen::to_value(&entries)
                .map_err(|error| format!("Semne de carte invalide: {error}"))?;
            set(message, "entries", &js_entries)
        }
        WorkerRequest::PdfA {
            document, options, ..
        } => {
            attach_document(message, transfer, &document)?;
            let js_opts = serde_wasm_bindgen::to_value(&options)
                .map_err(|error| format!("Nu am putut serializa opțiunile PDF/A: {error}"))?;
            set(message, "options", &js_opts)
        }
        _ => Ok(()),
    }
}

fn attach_zip_entries(
    message: &Object,
    transfer: &Array,
    files: Vec<(String, Uint8Array)>,
) -> Result<(), String> {
    let entries = Array::new();
    for (name, bytes) in files {
        let item = Object::new();
        transfer.push(&bytes.buffer());
        set(&item, "name", &JsValue::from_str(&name))?;
        set(&item, "bytes", bytes.as_ref())?;
        entries.push(&item);
    }
    set(message, "files", &entries.into())
}

fn render_options_to_js(options: RenderOptions) -> Result<Object, String> {
    let value = Object::new();
    set(&value, "dpi", &options.dpi.into())?;
    if let Some(max_dim) = options.max_dimension_px {
        set(&value, "max_dimension_px", &max_dim.into())?;
    }
    set(
        &value,
        "transparent_background",
        &options.transparent_background.into(),
    )?;
    Ok(value)
}

fn encrypt_options_to_js(options: &EncryptOptions) -> Result<Object, String> {
    let perms = Object::new();
    set(
        &perms,
        "allow_print",
        &options.permissions.allow_print.into(),
    )?;
    set(
        &perms,
        "allow_high_quality_print",
        &options.permissions.allow_high_quality_print.into(),
    )?;
    set(&perms, "allow_copy", &options.permissions.allow_copy.into())?;
    set(
        &perms,
        "allow_modify",
        &options.permissions.allow_modify.into(),
    )?;
    set(
        &perms,
        "allow_annotate",
        &options.permissions.allow_annotate.into(),
    )?;
    set(
        &perms,
        "allow_fill_forms",
        &options.permissions.allow_fill_forms.into(),
    )?;
    set(
        &perms,
        "allow_assemble",
        &options.permissions.allow_assemble.into(),
    )?;

    let value = Object::new();
    set(
        &value,
        "user_password",
        &JsValue::from_str(&options.user_password),
    )?;
    set(
        &value,
        "owner_password",
        &JsValue::from_str(&options.owner_password),
    )?;
    set(&value, "permissions", &perms.into())?;
    Ok(value)
}

fn sign_options_to_js(options: &SignOptions) -> Result<Object, String> {
    let value = Object::new();
    set(
        &value,
        "signer_name",
        &JsValue::from_str(&options.signer_name),
    )?;
    for (key, maybe) in [
        ("organization", options.organization.as_deref()),
        ("reason", options.reason.as_deref()),
        ("location", options.location.as_deref()),
        ("contact_info", options.contact_info.as_deref()),
        ("private_key_pem", options.private_key_pem.as_deref()),
        ("certificate_pem", options.certificate_pem.as_deref()),
    ] {
        if let Some(text) = maybe
            && !text.trim().is_empty()
        {
            set(&value, key, &JsValue::from_str(text))?;
        }
    }
    if let Some(stamp) = options.visible_stamp {
        let stamp_obj = Object::new();
        set(&stamp_obj, "page", &stamp.page.into())?;
        set(
            &stamp_obj,
            "rectangle",
            &rectangle_to_js(stamp.rectangle)?.into(),
        )?;
        set(&value, "visible_stamp", &stamp_obj.into())?;
    }
    Ok(value)
}

fn compress_to_js(options: CompressOptions) -> Result<Object, String> {
    let value = Object::new();
    set(&value, "strip_metadata", &options.strip_metadata.into())?;
    Ok(value)
}

fn attach_document(message: &Object, transfer: &Array, bytes: &Uint8Array) -> Result<(), String> {
    transfer.push(&bytes.buffer());
    set(message, "document", bytes.as_ref())
}

fn attach_buffer_list(
    message: &Object,
    transfer: &Array,
    key: &str,
    items: Vec<Uint8Array>,
) -> Result<(), String> {
    let values = Array::new();
    for bytes in items {
        transfer.push(&bytes.buffer());
        values.push(&bytes);
    }
    set(message, key, &values.into())
}

fn rectangle_to_js(rectangle: PdfRect) -> Result<Object, String> {
    let value = Object::new();
    set(&value, "left", &rectangle.left.into())?;
    set(&value, "bottom", &rectangle.bottom.into())?;
    set(&value, "right", &rectangle.right.into())?;
    set(&value, "top", &rectangle.top.into())?;
    Ok(value)
}

fn watermark_to_js(options: &WatermarkOptions) -> Result<Object, String> {
    let value = Object::new();
    set(&value, "text", &JsValue::from_str(&options.text))?;
    set(&value, "x", &options.x.into())?;
    set(&value, "y", &options.y.into())?;
    set(&value, "font_size", &options.font_size.into())?;
    set(&value, "rotation_degrees", &options.rotation_degrees.into())?;
    set(&value, "opacity", &options.opacity.into())?;
    Ok(value)
}

fn images_options_to_js(options: ImagesToPdfOptions) -> Result<Object, String> {
    let value = Object::new();
    set(
        &value,
        "page_size",
        &JsValue::from_str(options.page_size.as_label()),
    )?;
    set(&value, "margin_pt", &options.margin_pt.into())?;
    Ok(value)
}

fn page_numbers_to_js(options: &PageNumberOptions) -> Result<Object, String> {
    let value = Object::new();
    set(&value, "template", &JsValue::from_str(&options.template))?;
    set(
        &value,
        "position",
        &JsValue::from_str(options.position.as_label()),
    )?;
    set(&value, "start_number", &options.start_number.into())?;
    set(&value, "font_size", &options.font_size.into())?;
    set(&value, "margin_pt", &options.margin_pt.into())?;
    set(&value, "opacity", &options.opacity.into())?;
    Ok(value)
}

fn metadata_to_js(update: &MetadataUpdate) -> Result<Object, String> {
    let value = Object::new();
    set(&value, "title", &JsValue::from_str(&update.title))?;
    set(&value, "author", &JsValue::from_str(&update.author))?;
    set(&value, "subject", &JsValue::from_str(&update.subject))?;
    set(&value, "keywords", &JsValue::from_str(&update.keywords))?;
    set(&value, "creator", &JsValue::from_str(&update.creator))?;
    set(&value, "producer", &JsValue::from_str(&update.producer))?;
    set(&value, "clear_xmp", &update.clear_xmp.into())?;
    Ok(value)
}

fn redactions_to_js(regions: Vec<RedactionRegion>) -> Result<Array, String> {
    let values = Array::new();
    for region in regions {
        let value = Object::new();
        set(&value, "page", &region.page.into())?;
        set(
            &value,
            "rectangle",
            &rectangle_to_js(region.rectangle)?.into(),
        )?;
        values.push(&value);
    }
    Ok(values)
}

fn ranges_to_js(ranges: Vec<PageRange>) -> Result<Array, String> {
    let values = Array::new();
    for range in ranges {
        let value = Object::new();
        set(&value, "start", &range.start.into())?;
        set(&value, "end", &range.end.into())?;
        values.push(&value);
    }
    Ok(values)
}

fn set(object: &Object, key: &str, value: &JsValue) -> Result<(), String> {
    Reflect::set(object, &JsValue::from_str(key), value)
        .map(|_| ())
        .map_err(|error| format!("Nu am putut construi cererea worker: {error:?}"))
}
