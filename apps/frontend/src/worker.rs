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
            | Self::Inspect { request_id, .. } => request_id,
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
    let mut documents = Vec::with_capacity(files.len());
    for file in files {
        let buffer = JsFuture::from(file.array_buffer())
            .await
            .map_err(|error| format!("Nu am putut citi {}: {error:?}", file.name()))?;
        documents.push(Uint8Array::new(&buffer));
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    match operation {
        Operation::Merge => Ok(WorkerRequest::Merge {
            request_id,
            documents,
        }),
        Operation::Split => Ok(WorkerRequest::Split {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
            ranges: options.ranges,
        }),
        Operation::Rotate => Ok(WorkerRequest::Rotate {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
            ranges: options.ranges,
            angle_degrees: options.angle_degrees,
        }),
        Operation::Reorder => Ok(WorkerRequest::Reorder {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
            order: options.order,
        }),
        Operation::Crop => Ok(WorkerRequest::Crop {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
            ranges: options.ranges,
            rectangle: options
                .rectangle
                .ok_or("Dreptunghiul de decupare lipsește.")?,
        }),
        Operation::Watermark => Ok(WorkerRequest::Watermark {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
            ranges: options.ranges,
            options: options
                .watermark
                .ok_or("Configurația watermark lipsește.")?,
        }),
        Operation::ExtractText => Ok(WorkerRequest::ExtractText {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
            ranges: options.ranges,
        }),
        Operation::Flatten => Ok(WorkerRequest::Flatten {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
        }),
        Operation::Compress => Ok(WorkerRequest::Compress {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
            options: options.compress,
        }),
        Operation::DeletePages => Ok(WorkerRequest::DeletePages {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
            ranges: options.ranges,
        }),
        Operation::Inspect => Ok(WorkerRequest::Inspect {
            request_id,
            document: documents.into_iter().next().ok_or("Fișierul lipsește.")?,
        }),
        Operation::Unknown => Err("Operația nu este suportată.".to_owned()),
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
                let values = Array::new();
                for bytes in documents {
                    transfer.push(&bytes.buffer());
                    values.push(&bytes);
                }
                set(&message, "documents", &values.into())?;
            }
            Self::Split {
                document, ranges, ..
            }
            | Self::ExtractText {
                document, ranges, ..
            }
            | Self::DeletePages {
                document, ranges, ..
            } => {
                attach_document(&message, &transfer, &document)?;
                set(&message, "ranges", &ranges_to_js(ranges)?.into())?;
            }
            Self::Rotate {
                document,
                ranges,
                angle_degrees,
                ..
            } => {
                attach_document(&message, &transfer, &document)?;
                set(&message, "ranges", &ranges_to_js(ranges)?.into())?;
                set(&message, "angle_degrees", &angle_degrees.into())?;
            }
            Self::Reorder {
                document, order, ..
            } => {
                attach_document(&message, &transfer, &document)?;
                let values = order.into_iter().map(JsValue::from).collect::<Array>();
                set(&message, "order", &values.into())?;
            }
            Self::Crop {
                document,
                ranges,
                rectangle,
                ..
            } => {
                attach_document(&message, &transfer, &document)?;
                set(&message, "ranges", &ranges_to_js(ranges)?.into())?;
                set(&message, "rectangle", &rectangle_to_js(rectangle)?.into())?;
            }
            Self::Watermark {
                document,
                ranges,
                options,
                ..
            } => {
                attach_document(&message, &transfer, &document)?;
                set(&message, "ranges", &ranges_to_js(ranges)?.into())?;
                set(&message, "options", &watermark_to_js(&options)?.into())?;
            }
            Self::Flatten { document, .. } | Self::Inspect { document, .. } => {
                attach_document(&message, &transfer, &document)?;
            }
            Self::Compress {
                document, options, ..
            } => {
                attach_document(&message, &transfer, &document)?;
                let value = Object::new();
                set(&value, "strip_metadata", &options.strip_metadata.into())?;
                set(&message, "options", &value.into())?;
            }
        }

        Ok((message.into(), transfer))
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
            Self::Inspect { .. } => "inspect",
        }
    }
}

fn attach_document(message: &Object, transfer: &Array, bytes: &Uint8Array) -> Result<(), String> {
    transfer.push(&bytes.buffer());
    set(message, "document", bytes.as_ref())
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
