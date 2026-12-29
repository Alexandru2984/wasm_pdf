use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use js_sys::{Array, Object, Reflect, Uint8Array};
use serde::Deserialize;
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

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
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

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DocumentInfo {
    pub pdf_version: String,
    pub page_count: u32,
    pub file_size_bytes: usize,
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
        Operation::Inspect => Ok(WorkerRequest::Inspect {
            request_id,
            document,
        }),
        Operation::Merge | Operation::ImagesToPdf | Operation::Unknown => {
            Err("Operația nu este suportată.".to_owned())
        }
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
        "success" => {
            let files_value = Reflect::get(data, &JsValue::from_str("files"))
                .map_err(|error| format!("Răspuns invalid de la worker: {error:?}"))?;
            let files_array = Array::from(&files_value);
            let mut files = Vec::with_capacity(files_array.length() as usize);
            for item in files_array.iter() {
                let name = get_string(&item, "name")
                    .ok_or_else(|| "Fișierul returnat nu are nume.".to_owned())?;
                let mime_type =
                    get_string(&item, "mime_type").unwrap_or_else(|| "application/pdf".to_owned());
                let raw_bytes = Reflect::get(&item, &JsValue::from_str("bytes"))
                    .map_err(|error| format!("Fișierul returnat nu conține bytes: {error:?}"))?;
                let bytes = raw_bytes.dyn_into::<Uint8Array>().map_err(|_| {
                    "Fișierul returnat nu are un buffer Uint8Array valid.".to_owned()
                })?;
                let size_bytes = bytes.byte_length();
                files.push(WorkerFile {
                    name,
                    mime_type,
                    bytes,
                    size_bytes,
                });
            }
            Ok(WorkerResponse::Success {
                operation,
                files,
                duration_ms,
            })
        }
        "inspected" => {
            let info_value = Reflect::get(data, &JsValue::from_str("info"))
                .map_err(|error| format!("Răspuns inspect invalid: {error:?}"))?;
            let info = serde_wasm_bindgen::from_value::<DocumentInfo>(info_value)
                .map_err(|error| format!("Metadate PDF invalide: {error}"))?;
            Ok(WorkerResponse::Inspected { info })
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
            Self::ImagesToPdf {
                images, options, ..
            } => {
                attach_buffer_list(&message, &transfer, "images", images)?;
                set(&message, "options", &images_options_to_js(options)?.into())?;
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
        | WorkerRequest::ExtractText {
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
        WorkerRequest::Merge { .. } | WorkerRequest::ImagesToPdf { .. } => Ok(()),
    }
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
