mod ai;
mod auth;
mod panels;
mod rag;
mod seo;
mod storage;
mod visual;
mod webhooks;
mod worker;

use std::collections::{BTreeMap, BTreeSet};

use auth::{AuthPanel, AuthSession};
use gloo::events::EventListener;
use gloo::net::http::Request;
use panels::{
    AnnotatePanel, BookmarksPanel, ComparePanel, CompareReportPanel, DecryptPanel, EncryptPanel,
    FillFormPanel, NupPanel, OcrPanel, OcrReportPanel, OutputPdfPreviewer, PdfAPanel,
    PdfAReportPanel, RenderPagesPanel, SignPanel, VerifyInputPanel, VerifyReportPanel,
};
use seo::{
    TOOLS, initial_operation_from_location, operation_from_path, seo_for, sync_head_and_url,
};
use serde::Serialize;
use visual::{
    AnnotateToolMode, CropPreview, PageSelectorGrid, RedactPreview, ReorderGrid, WatermarkPreview,
    expand_ranges, pages_to_range_string,
};
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    BlobPropertyBag, DragEvent, Event, File, FilePropertyBag, HtmlInputElement, HtmlSelectElement,
    InputEvent, MouseEvent, Url,
};
use worker::{
    AnnotationItem, BookmarkEntry, CompareOptions, CompareReport, CompressOptions, DocumentInfo,
    EncryptOptions, FormFieldInfo, FormFillOptions, ImagePageSize, ImagesToPdfOptions,
    MetadataUpdate, NupOptions, OcrOptions, OcrReport, Operation, OperationOptions,
    PageNumberOptions, PageNumberPosition, PageRange, PdfAConvertOptions, PdfAValidationReport,
    PdfPermissions, PdfRect, RedactionRegion, RenderOptions, SignOptions,
    SignatureVerificationReport, VisibleSignatureStamp, WatermarkOptions, WorkerResponse,
};
use yew::prelude::*;

const MAX_WATERMARK_CHARS: usize = 256;

const CHAIN_TARGETS: [(Operation, &str); 18] = [
    (Operation::Compress, "Compress"),
    (Operation::Annotate, "Adnotează"),
    (Operation::FillForm, "Formulare"),
    (Operation::PdfA, "PDF/A-2b"),
    (Operation::Nup, "N-Up"),
    (Operation::SetBookmarks, "Semne de carte"),
    (Operation::Compare, "Compară"),
    (Operation::Watermark, "Watermark"),
    (Operation::PageNumbers, "Numerotare"),
    (Operation::Redact, "Redact"),
    (Operation::Sign, "Semnează"),
    (Operation::VerifySignatures, "Verifică"),
    (Operation::Encrypt, "Protejează"),
    (Operation::RenderPages, "PDF → PNG"),
    (Operation::Ocr, "OCR"),
    (Operation::Split, "Split"),
    (Operation::Rotate, "Rotate"),
    (Operation::ExtractImages, "Extrage imagini"),
];

#[derive(Clone, PartialEq)]
struct DownloadFile {
    name: String,
    url: String,
    size_bytes: u64,
    chain_pdf: Option<File>,
    raw_file: Option<File>,
}

#[derive(Clone, PartialEq)]
struct ProcessSummary {
    duration_ms: u64,
    input_bytes: u64,
    output_bytes: u64,
}

#[function_component(App)]
#[allow(clippy::too_many_lines)]
fn app() -> Html {
    let operation = use_state(initial_operation_from_location);
    let files = use_state(Vec::<File>::new);
    let drag_active = use_state(|| false);
    let doc_info = use_state(|| None::<DocumentInfo>);
    let inspecting = use_state(|| false);
    let page_thumbnails = use_state(BTreeMap::<u32, String>::new);
    let active_preview_url = use_state(|| None::<String>);
    let range_text = use_state(|| {
        if *operation == Operation::Ocr {
            String::new()
        } else {
            "1-1".to_owned()
        }
    });
    let angle_degrees = use_state(|| 90_i16);
    let order_text = use_state(String::new);
    let crop_text = use_state(|| "0, 0, 595, 842".to_owned());
    let watermark_text = use_state(|| "CONFIDENȚIAL".to_owned());
    let watermark_geometry = use_state(|| "72, 400, 48, 30, 0.25".to_owned());
    let strip_metadata = use_state(|| false);
    let image_page_size = use_state(|| ImagePageSize::FitA4);
    let image_margin = use_state(|| "24".to_owned());
    let page_num_template = use_state(|| "Pagina {page} / {total}".to_owned());
    let page_num_position = use_state(|| PageNumberPosition::BottomCenter);
    let page_num_start = use_state(|| "1".to_owned());
    let page_num_style = use_state(|| "11, 28, 0.85".to_owned());
    let meta_title = use_state(String::new);
    let meta_author = use_state(String::new);
    let meta_subject = use_state(String::new);
    let meta_keywords = use_state(String::new);
    let meta_creator = use_state(String::new);
    let meta_producer = use_state(String::new);
    let meta_clear_xmp = use_state(|| true);
    let redact_page = use_state(|| 1_u32);
    let redact_box_text = use_state(|| "72, 680, 320, 740".to_owned());
    let redaction_regions = use_state(Vec::<RedactionRegion>::new);
    let render_dpi = use_state(|| "144".to_owned());
    let render_transparent = use_state(|| false);
    let enc_user_pass = use_state(String::new);
    let enc_owner_pass = use_state(String::new);
    let enc_permissions = use_state(PdfPermissions::default);
    let dec_password = use_state(String::new);
    let sign_name = use_state(String::new);
    let sign_org = use_state(String::new);
    let sign_reason = use_state(String::new);
    let sign_location = use_state(String::new);
    let sign_key_pem = use_state(String::new);
    let sign_cert_pem = use_state(String::new);
    let sign_visible = use_state(|| true);
    let sign_stamp_page = use_state(|| 1_u32);
    let sign_stamp_box = use_state(|| "340, 48, 555, 128".to_owned());
    let verify_roots_pem = use_state(String::new);
    let verify_report = use_state(|| None::<(SignatureVerificationReport, u64)>);
    let ann_page = use_state(|| 1_u32);
    let ann_mode = use_state(|| AnnotateToolMode::Text);
    let ann_text = use_state(|| "Notă aprobată".to_owned());
    let ann_font_size = use_state(|| 14.0_f32);
    let ann_stroke = use_state(|| 2.0_f32);
    let ann_color = use_state(|| [0.08_f32, 0.28, 0.72]);
    let annotations = use_state(Vec::<AnnotationItem>::new);
    let form_fields = use_state(Vec::<FormFieldInfo>::new);
    let form_values = use_state(BTreeMap::<String, String>::new);
    let form_flatten = use_state(|| false);
    let forms_loading = use_state(|| false);
    let pdfa_validate_only = use_state(|| false);
    let pdfa_title = use_state(String::new);
    let pdfa_author = use_state(String::new);
    let pdfa_report = use_state(|| None::<(PdfAValidationReport, u64)>);
    let compare_options = use_state(|| CompareOptions {
        dpi: 108.0,
        threshold: 8,
    });
    let compare_report = use_state(|| None::<(CompareReport, [String; 2], u64)>);
    let nup_options = use_state(|| NupOptions {
        columns: 2,
        rows: 1,
        width: 842.0,
        height: 595.0,
        margin: 18.0,
        gap: 12.0,
    });
    let bookmark_text = use_state(String::new);
    let ocr_options = use_state(OcrOptions::default);
    let ocr_report = use_state(|| None::<(OcrReport, String, u64)>);
    let output_preview = use_state(|| None::<(File, String, u32, u32)>);
    let output_preview_url = use_state(|| None::<String>);
    let output_preview_loading = use_state(|| false);
    let zip_download = use_state(|| None::<DownloadFile>);
    let zipping = use_state(|| false);
    let busy = use_state(|| false);
    let error = use_state(|| None::<String>);
    let downloads = use_state(Vec::<DownloadFile>::new);
    let process_summary = use_state(|| None::<ProcessSummary>);
    let auth_session = use_state(|| None::<AuthSession>);
    let history_revision = use_state(|| 0_u32);

    // Pre-warm the persistent PDF Web Worker and keep browser Back/Forward in sync.
    {
        let operation = operation.clone();
        use_effect_with((), move |()| {
            worker::warm_up();
            sync_head_and_url(*operation, false);
            let listener = web_sys::window().map(|window| {
                EventListener::new(&window, "popstate", move |_| {
                    if let Some(win) = web_sys::window()
                        && let Ok(path) = win.location().pathname()
                    {
                        let next = operation_from_path(&path);
                        operation.set(next);
                        sync_head_and_url(next, false);
                    }
                })
            });
            move || drop(listener)
        });
    }

    // Automatically inspect the primary PDF locally whenever a single PDF is loaded.
    {
        let primary_file = files.first().cloned();
        let file_count = files.len();
        let current_op = *operation;
        let doc_info = doc_info.clone();
        let inspecting = inspecting.clone();
        let range_text = range_text.clone();
        let order_text = order_text.clone();
        let crop_text = crop_text.clone();
        let meta_title = meta_title.clone();
        let meta_author = meta_author.clone();
        let meta_subject = meta_subject.clone();
        let meta_keywords = meta_keywords.clone();
        let meta_creator = meta_creator.clone();
        let meta_producer = meta_producer.clone();
        let file_signature = primary_file
            .as_ref()
            .map(|file| (file.name(), file.size().to_bits(), file_count, current_op));
        use_effect_with(file_signature, move |_| {
            if let Some(file) = primary_file
                && file_count == 1
                && current_op != Operation::ImagesToPdf
            {
                inspecting.set(true);
                let doc_info = doc_info.clone();
                let inspecting = inspecting.clone();
                let range_text = range_text.clone();
                let order_text = order_text.clone();
                let crop_text = crop_text.clone();
                let meta_title = meta_title.clone();
                let meta_author = meta_author.clone();
                let meta_subject = meta_subject.clone();
                let meta_keywords = meta_keywords.clone();
                let meta_creator = meta_creator.clone();
                let meta_producer = meta_producer.clone();
                spawn_local(async move {
                    let Ok(request) = worker::read_inspect_request(file).await else {
                        inspecting.set(false);
                        return;
                    };
                    let callback_inspecting = inspecting.clone();
                    let callback =
                        Callback::from(move |response: Result<WorkerResponse, String>| {
                            callback_inspecting.set(false);
                            if let Ok(WorkerResponse::Inspected { info }) = response {
                                if let Some(first_page) = info.pages.first() {
                                    let box_rect = first_page.media_box;
                                    crop_text.set(format!(
                                        "{:.0}, {:.0}, {:.0}, {:.0}",
                                        box_rect.left,
                                        box_rect.bottom,
                                        box_rect.right,
                                        box_rect.top
                                    ));
                                }
                                if info.page_count > 0 {
                                    if current_op == Operation::Split {
                                        range_text.set(format!("1-{}", info.page_count));
                                    }
                                    if order_text.trim().is_empty() && info.page_count <= 200 {
                                        order_text.set(sequential_order(info.page_count));
                                    }
                                }
                                meta_title.set(info.metadata.title.clone().unwrap_or_default());
                                meta_author.set(info.metadata.author.clone().unwrap_or_default());
                                meta_subject.set(info.metadata.subject.clone().unwrap_or_default());
                                meta_keywords
                                    .set(info.metadata.keywords.clone().unwrap_or_default());
                                meta_creator.set(info.metadata.creator.clone().unwrap_or_default());
                                meta_producer
                                    .set(info.metadata.producer.clone().unwrap_or_default());
                                doc_info.set(Some(info));
                            } else {
                                doc_info.set(None);
                            }
                        });
                    if worker::dispatch(request, callback).is_err() {
                        inspecting.set(false);
                    }
                });
            } else {
                doc_info.set(None);
                inspecting.set(false);
            }
            || ()
        });
    }

    // Render real PDF page thumbnails via hayro for visual grids (first 24 pages, 180px max edge).
    {
        let primary_file = files.first().cloned();
        let info_snapshot = (*doc_info).clone();
        let current_op = *operation;
        let page_thumbnails = page_thumbnails.clone();
        let thumb_key = primary_file
            .as_ref()
            .zip(info_snapshot.as_ref())
            .map(|(f, info)| {
                (
                    f.name(),
                    f.size().to_bits(),
                    info.page_count,
                    info.encrypted,
                    current_op,
                )
            });
        use_effect_with(thumb_key, move |_| {
            let needs_grid = matches!(
                current_op,
                Operation::Split
                    | Operation::DeletePages
                    | Operation::Rotate
                    | Operation::Reorder
                    | Operation::Crop
                    | Operation::Watermark
                    | Operation::ExtractText
                    | Operation::ExtractImages
                    | Operation::PageNumbers
                    | Operation::RenderPages
            );
            revoke_map_urls(&page_thumbnails);
            page_thumbnails.set(BTreeMap::new());
            if needs_grid
                && let Some(file) = primary_file
                && let Some(info) = info_snapshot
                && !info.encrypted
                && info.page_count > 0
            {
                let end = info.page_count.min(24);
                let page_thumbnails = page_thumbnails.clone();
                spawn_local(async move {
                    let Ok(req) = worker::read_render_preview_request(
                        file,
                        vec![PageRange { start: 1, end }],
                        180,
                    )
                    .await
                    else {
                        return;
                    };
                    let cb = Callback::from(move |response: Result<WorkerResponse, String>| {
                        if let Ok(WorkerResponse::Success { files, .. }) = response {
                            let mut next = BTreeMap::new();
                            for item in files {
                                if let Some(page_num) = item.page_number
                                    && let Ok(url) = bytes_to_blob_url(&item.bytes, &item.mime_type)
                                {
                                    next.insert(page_num, url);
                                }
                            }
                            revoke_map_urls(&page_thumbnails);
                            page_thumbnails.set(next);
                        }
                    });
                    let _ = worker::dispatch(req, cb);
                });
            }
            || ()
        });
    }

    // Render crisp active-page preview via hayro behind interactive SVG overlays.
    {
        let primary_file = files.first().cloned();
        let info_snapshot = (*doc_info).clone();
        let current_op = *operation;
        let target_page = match current_op {
            Operation::Redact => (*redact_page).max(1),
            Operation::Sign => (*sign_stamp_page).max(1),
            Operation::Annotate => (*ann_page).max(1),
            _ => 1,
        };
        let active_preview_url = active_preview_url.clone();
        let preview_key = primary_file
            .as_ref()
            .zip(info_snapshot.as_ref())
            .map(|(f, info)| {
                (
                    f.name(),
                    f.size().to_bits(),
                    info.page_count,
                    info.encrypted,
                    current_op,
                    target_page,
                )
            });
        use_effect_with(preview_key, move |_| {
            let needs_overlay = matches!(
                current_op,
                Operation::Crop
                    | Operation::Watermark
                    | Operation::Redact
                    | Operation::Sign
                    | Operation::Annotate
            );
            revoke_opt_url(&active_preview_url);
            active_preview_url.set(None);
            if needs_overlay
                && let Some(file) = primary_file
                && let Some(info) = info_snapshot
                && !info.encrypted
                && info.page_count > 0
            {
                let clamped = target_page.clamp(1, info.page_count);
                let active_preview_url = active_preview_url.clone();
                spawn_local(async move {
                    let Ok(req) = worker::read_render_preview_request(
                        file,
                        vec![PageRange {
                            start: clamped,
                            end: clamped,
                        }],
                        820,
                    )
                    .await
                    else {
                        return;
                    };
                    let cb = Callback::from(move |response: Result<WorkerResponse, String>| {
                        if let Ok(WorkerResponse::Success { files, .. }) = response
                            && let Some(first) = files.into_iter().next()
                            && let Ok(url) = bytes_to_blob_url(&first.bytes, &first.mime_type)
                        {
                            revoke_opt_url(&active_preview_url);
                            active_preview_url.set(Some(url));
                        }
                    });
                    let _ = worker::dispatch(req, cb);
                });
            }
            || ()
        });
    }

    // Auto-inspect interactive AcroForm fields when a PDF is loaded into FillForm.
    {
        let primary_file = files.first().cloned();
        let info_snapshot = (*doc_info).clone();
        let current_op = *operation;
        let form_fields = form_fields.clone();
        let form_values = form_values.clone();
        let forms_loading = forms_loading.clone();
        let forms_key = primary_file
            .as_ref()
            .zip(info_snapshot.as_ref())
            .map(|(f, info)| (f.name(), f.size().to_bits(), info.encrypted, current_op));
        use_effect_with(forms_key, move |_| {
            form_fields.set(Vec::new());
            form_values.set(BTreeMap::new());
            if current_op == Operation::FillForm
                && let Some(file) = primary_file
                && let Some(info) = info_snapshot
                && !info.encrypted
            {
                forms_loading.set(true);
                let form_fields = form_fields.clone();
                let form_values = form_values.clone();
                let forms_loading = forms_loading.clone();
                spawn_local(async move {
                    let Ok(req) = worker::read_inspect_forms_request(file).await else {
                        forms_loading.set(false);
                        return;
                    };
                    let cb_loading = forms_loading.clone();
                    let cb = Callback::from(move |response: Result<WorkerResponse, String>| {
                        cb_loading.set(false);
                        if let Ok(WorkerResponse::FormsInspected { fields }) = response {
                            let mut initial = BTreeMap::new();
                            for field in &fields {
                                initial.insert(field.name.clone(), field.value.clone());
                            }
                            form_values.set(initial);
                            form_fields.set(fields);
                        }
                    });
                    if worker::dispatch(req, cb).is_err() {
                        forms_loading.set(false);
                    }
                });
            } else {
                forms_loading.set(false);
            }
            || ()
        });
    }

    // Render the active page of an output PDF via hayro for live pre-download inspection.
    {
        let preview_state = (*output_preview).clone();
        let output_preview_url = output_preview_url.clone();
        let output_preview_loading = output_preview_loading.clone();
        let out_key = preview_state
            .as_ref()
            .map(|(f, name, page, total)| (name.clone(), f.size().to_bits(), *page, *total));
        use_effect_with(out_key, move |_| {
            revoke_opt_url(&output_preview_url);
            output_preview_url.set(None);
            if let Some((file, _name, page, _total)) = preview_state {
                output_preview_loading.set(true);
                let output_preview_url = output_preview_url.clone();
                let output_preview_loading = output_preview_loading.clone();
                spawn_local(async move {
                    let Ok(req) = worker::read_render_preview_request(
                        file,
                        vec![PageRange {
                            start: page,
                            end: page,
                        }],
                        920,
                    )
                    .await
                    else {
                        output_preview_loading.set(false);
                        return;
                    };
                    let cb_loading = output_preview_loading.clone();
                    let cb = Callback::from(move |response: Result<WorkerResponse, String>| {
                        cb_loading.set(false);
                        if let Ok(WorkerResponse::Success { files, .. }) = response
                            && let Some(first) = files.into_iter().next()
                            && let Ok(url) = bytes_to_blob_url(&first.bytes, &first.mime_type)
                        {
                            revoke_opt_url(&output_preview_url);
                            output_preview_url.set(Some(url));
                        }
                    });
                    if worker::dispatch(req, cb).is_err() {
                        output_preview_loading.set(false);
                    }
                });
            } else {
                output_preview_loading.set(false);
            }
            || ()
        });
    }

    let select_operation = {
        let operation = operation.clone();
        let files = files.clone();
        let doc_info = doc_info.clone();
        let downloads = downloads.clone();
        let process_summary = process_summary.clone();
        let range_text = range_text.clone();
        let order_text = order_text.clone();
        let redact_page = redact_page.clone();
        let redaction_regions = redaction_regions.clone();
        let sign_stamp_page = sign_stamp_page.clone();
        let verify_report = verify_report.clone();
        let ann_page = ann_page.clone();
        let annotations = annotations.clone();
        let form_fields = form_fields.clone();
        let form_values = form_values.clone();
        let pdfa_report = pdfa_report.clone();
        let compare_report = compare_report.clone();
        let ocr_report = ocr_report.clone();
        let output_preview = output_preview.clone();
        let zip_download = zip_download.clone();
        let error = error.clone();
        Callback::from(move |next: Operation| {
            operation.set(next);
            sync_head_and_url(next, true);
            range_text.set(match next {
                Operation::Split => "1-1".to_owned(),
                Operation::DeletePages => "1".to_owned(),
                _ => String::new(),
            });
            order_text.set(String::new());
            redact_page.set(1);
            sign_stamp_page.set(1);
            ann_page.set(1);
            redaction_regions.set(Vec::new());
            annotations.set(Vec::new());
            form_fields.set(Vec::new());
            form_values.set(BTreeMap::new());
            verify_report.set(None);
            pdfa_report.set(None);
            compare_report.set(None);
            ocr_report.set(None);
            output_preview.set(None);
            revoke_opt_download(&zip_download);
            zip_download.set(None);
            files.set(Vec::new());
            doc_info.set(None);
            error.set(None);
            process_summary.set(None);
            revoke_downloads(&downloads);
            downloads.set(Vec::new());
        })
    };

    let chain_pdf_to = {
        let operation = operation.clone();
        let files = files.clone();
        let doc_info = doc_info.clone();
        let downloads = downloads.clone();
        let process_summary = process_summary.clone();
        let range_text = range_text.clone();
        let order_text = order_text.clone();
        let redact_page = redact_page.clone();
        let sign_stamp_page = sign_stamp_page.clone();
        let redaction_regions = redaction_regions.clone();
        let verify_report = verify_report.clone();
        let ann_page = ann_page.clone();
        let annotations = annotations.clone();
        let form_fields = form_fields.clone();
        let form_values = form_values.clone();
        let pdfa_report = pdfa_report.clone();
        let compare_report = compare_report.clone();
        let ocr_report = ocr_report.clone();
        let output_preview = output_preview.clone();
        let zip_download = zip_download.clone();
        let error = error.clone();
        Callback::from(move |(next, file): (Operation, File)| {
            operation.set(next);
            sync_head_and_url(next, true);
            range_text.set(match next {
                Operation::Split => "1-1".to_owned(),
                Operation::DeletePages => "1".to_owned(),
                _ => String::new(),
            });
            order_text.set(String::new());
            redact_page.set(1);
            sign_stamp_page.set(1);
            ann_page.set(1);
            redaction_regions.set(Vec::new());
            annotations.set(Vec::new());
            form_fields.set(Vec::new());
            form_values.set(BTreeMap::new());
            verify_report.set(None);
            pdfa_report.set(None);
            compare_report.set(None);
            ocr_report.set(None);
            output_preview.set(None);
            revoke_opt_download(&zip_download);
            zip_download.set(None);
            doc_info.set(None);
            error.set(None);
            process_summary.set(None);
            revoke_downloads(&downloads);
            downloads.set(Vec::new());
            files.set(vec![file]);
        })
    };

    let open_output_preview = {
        let output_preview = output_preview.clone();
        let output_preview_loading = output_preview_loading.clone();
        let error = error.clone();
        Callback::from(move |(file, name): (File, String)| {
            output_preview_loading.set(true);
            let output_preview = output_preview.clone();
            let output_preview_loading = output_preview_loading.clone();
            let error = error.clone();
            spawn_local(async move {
                let Ok(req) = worker::read_inspect_request(file.clone()).await else {
                    output_preview_loading.set(false);
                    return;
                };
                let cb_loading = output_preview_loading.clone();
                let cb = Callback::from(move |response: Result<WorkerResponse, String>| {
                    match response {
                        Ok(WorkerResponse::Inspected { info }) => {
                            if info.encrypted {
                                cb_loading.set(false);
                                error.set(Some(
                                "PDF-ul rezultat este criptat cu parolă și nu poate fi previzualizat fără decriptare."
                                    .to_owned(),
                            ));
                            } else {
                                output_preview.set(Some((
                                    file.clone(),
                                    name.clone(),
                                    1,
                                    info.page_count.max(1),
                                )));
                            }
                        }
                        _ => cb_loading.set(false),
                    }
                });
                if worker::dispatch(req, cb).is_err() {
                    output_preview_loading.set(false);
                }
            });
        })
    };

    let on_operation_change = {
        let select_operation = select_operation.clone();
        Callback::from(move |event: Event| {
            let input = event.target_unchecked_into::<HtmlSelectElement>();
            select_operation.emit(Operation::from_label(input.value().as_str()));
        })
    };

    let accept_files = {
        let operation = operation.clone();
        let files = files.clone();
        let error = error.clone();
        let downloads = downloads.clone();
        let process_summary = process_summary.clone();
        let verify_report = verify_report.clone();
        let pdfa_report = pdfa_report.clone();
        let compare_report = compare_report.clone();
        let ocr_report = ocr_report.clone();
        let output_preview = output_preview.clone();
        Callback::from(move |incoming: Vec<File>| {
            let is_images_mode = *operation == Operation::ImagesToPdf;
            let accepted = incoming
                .into_iter()
                .filter(|file| {
                    if is_images_mode {
                        is_image_file(file)
                    } else {
                        is_pdf_file(file)
                    }
                })
                .collect::<Vec<_>>();
            if accepted.is_empty() {
                let message = if is_images_mode {
                    "Selectează sau trage imagini valide JPEG (.jpg) sau PNG (.png)."
                } else {
                    "Selectează sau trage fișiere PDF valide (.pdf)."
                };
                error.set(Some(message.to_owned()));
                return;
            }
            if matches!(
                *operation,
                Operation::Merge | Operation::ImagesToPdf | Operation::Compare
            ) {
                let mut combined = (*files).clone();
                combined.extend(accepted);
                if *operation == Operation::Compare && combined.len() > 2 {
                    error.set(Some(
                        "Comparația acceptă exact două PDF-uri. Elimină un fișier din listă."
                            .to_owned(),
                    ));
                    return;
                }
                files.set(combined);
            } else {
                files.set(accepted.into_iter().take(1).collect());
            }
            error.set(None);
            process_summary.set(None);
            verify_report.set(None);
            pdfa_report.set(None);
            compare_report.set(None);
            ocr_report.set(None);
            output_preview.set(None);
            revoke_downloads(&downloads);
            downloads.set(Vec::new());
        })
    };

    let on_files_change = {
        let accept_files = accept_files.clone();
        Callback::from(move |event: Event| {
            let input = event.target_unchecked_into::<HtmlInputElement>();
            let selected = input
                .files()
                .map(|list| {
                    (0..list.length())
                        .filter_map(|index| list.get(index))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !selected.is_empty() {
                accept_files.emit(selected);
            }
            input.set_value("");
        })
    };

    let on_drag_over = {
        let drag_active = drag_active.clone();
        Callback::from(move |event: DragEvent| {
            event.prevent_default();
            if !*drag_active {
                drag_active.set(true);
            }
        })
    };

    let on_drag_leave = {
        let drag_active = drag_active.clone();
        Callback::from(move |event: DragEvent| {
            event.prevent_default();
            drag_active.set(false);
        })
    };

    let on_drop = {
        let drag_active = drag_active.clone();
        let accept_files = accept_files.clone();
        let busy = busy.clone();
        Callback::from(move |event: DragEvent| {
            event.prevent_default();
            drag_active.set(false);
            if *busy {
                return;
            }
            let dropped = event
                .data_transfer()
                .and_then(|transfer| transfer.files())
                .map(|list| {
                    (0..list.length())
                        .filter_map(|index| list.get(index))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !dropped.is_empty() {
                accept_files.emit(dropped);
            }
        })
    };

    let on_range_change = {
        let range_text = range_text.clone();
        Callback::from(move |event: InputEvent| {
            let input = event.target_unchecked_into::<HtmlInputElement>();
            range_text.set(input.value());
        })
    };

    let on_angle_change = {
        let angle_degrees = angle_degrees.clone();
        Callback::from(move |event: Event| {
            let input = event.target_unchecked_into::<HtmlSelectElement>();
            let angle = input.value().parse::<i16>().unwrap_or(90);
            angle_degrees.set(angle);
        })
    };

    let on_strip_metadata_change = {
        let strip_metadata = strip_metadata.clone();
        Callback::from(move |event: Event| {
            let input = event.target_unchecked_into::<HtmlInputElement>();
            strip_metadata.set(input.checked());
        })
    };

    let on_process = {
        let operation = operation.clone();
        let files = files.clone();
        let range_text = range_text.clone();
        let angle_degrees = angle_degrees.clone();
        let order_text = order_text.clone();
        let crop_text = crop_text.clone();
        let watermark_text = watermark_text.clone();
        let watermark_geometry = watermark_geometry.clone();
        let strip_metadata = strip_metadata.clone();
        let image_page_size = image_page_size.clone();
        let image_margin = image_margin.clone();
        let page_num_template = page_num_template.clone();
        let page_num_position = page_num_position.clone();
        let page_num_start = page_num_start.clone();
        let page_num_style = page_num_style.clone();
        let meta_title = meta_title.clone();
        let meta_author = meta_author.clone();
        let meta_subject = meta_subject.clone();
        let meta_keywords = meta_keywords.clone();
        let meta_creator = meta_creator.clone();
        let meta_producer = meta_producer.clone();
        let meta_clear_xmp = meta_clear_xmp.clone();
        let redaction_regions = redaction_regions.clone();
        let render_dpi = render_dpi.clone();
        let render_transparent = render_transparent.clone();
        let enc_user_pass = enc_user_pass.clone();
        let enc_owner_pass = enc_owner_pass.clone();
        let enc_permissions = enc_permissions.clone();
        let dec_password = dec_password.clone();
        let sign_name = sign_name.clone();
        let sign_org = sign_org.clone();
        let sign_reason = sign_reason.clone();
        let sign_location = sign_location.clone();
        let sign_key_pem = sign_key_pem.clone();
        let sign_cert_pem = sign_cert_pem.clone();
        let sign_visible = sign_visible.clone();
        let sign_stamp_page = sign_stamp_page.clone();
        let sign_stamp_box = sign_stamp_box.clone();
        let verify_roots_pem = verify_roots_pem.clone();
        let verify_report = verify_report.clone();
        let annotations = annotations.clone();
        let form_fields = form_fields.clone();
        let form_values = form_values.clone();
        let form_flatten = form_flatten.clone();
        let compare_options = compare_options.clone();
        let nup_options = nup_options.clone();
        let ocr_options = ocr_options.clone();
        let bookmark_text = bookmark_text.clone();
        let pdfa_validate_only = pdfa_validate_only.clone();
        let pdfa_title = pdfa_title.clone();
        let pdfa_author = pdfa_author.clone();
        let pdfa_report = pdfa_report.clone();
        let compare_report = compare_report.clone();
        let ocr_report = ocr_report.clone();
        let output_preview = output_preview.clone();
        let zip_download = zip_download.clone();
        let busy = busy.clone();
        let error = error.clone();
        let downloads = downloads.clone();
        let process_summary = process_summary.clone();
        Callback::from(move |_| {
            if *busy {
                return;
            }
            let selected_files = (*files).clone();
            let current_operation = *operation;
            if selected_files.is_empty() {
                error.set(Some("Selectează cel puțin un fișier.".to_owned()));
                return;
            }
            if current_operation == Operation::Compare && selected_files.len() != 2 {
                error.set(Some(
                    "Selectează exact două PDF-uri, în ordinea original / revizuit.".to_owned(),
                ));
                return;
            }
            if !matches!(
                current_operation,
                Operation::Merge | Operation::ImagesToPdf | Operation::Compare
            ) && selected_files.len() != 1
            {
                error.set(Some("Operația acceptă exact un fișier PDF.".to_owned()));
                return;
            }
            let ranges = if matches!(current_operation, Operation::Split | Operation::DeletePages)
                || (matches!(
                    current_operation,
                    Operation::Rotate
                        | Operation::Crop
                        | Operation::Watermark
                        | Operation::ExtractText
                        | Operation::ExtractImages
                        | Operation::PageNumbers
                        | Operation::RenderPages
                        | Operation::Ocr
                ) && !range_text.trim().is_empty())
            {
                match parse_ranges(&range_text) {
                    Ok(ranges) => ranges,
                    Err(message) => {
                        error.set(Some(message));
                        return;
                    }
                }
            } else {
                Vec::new()
            };
            let current_angle = *angle_degrees;
            let order = if current_operation == Operation::Reorder {
                match parse_order(&order_text) {
                    Ok(order) => order,
                    Err(message) => {
                        error.set(Some(message));
                        return;
                    }
                }
            } else {
                Vec::new()
            };
            let rectangle = if current_operation == Operation::Crop {
                match parse_rectangle(&crop_text) {
                    Ok(rectangle) => Some(rectangle),
                    Err(message) => {
                        error.set(Some(message));
                        return;
                    }
                }
            } else {
                None
            };
            let watermark = if current_operation == Operation::Watermark {
                match parse_watermark(&watermark_text, &watermark_geometry) {
                    Ok(options) => Some(options),
                    Err(message) => {
                        error.set(Some(message));
                        return;
                    }
                }
            } else {
                None
            };
            let images_to_pdf = if current_operation == Operation::ImagesToPdf {
                match parse_images_options(*image_page_size, &image_margin) {
                    Ok(options) => Some(options),
                    Err(message) => {
                        error.set(Some(message));
                        return;
                    }
                }
            } else {
                None
            };
            let page_numbers = if current_operation == Operation::PageNumbers {
                match parse_page_numbers(
                    &page_num_template,
                    *page_num_position,
                    &page_num_start,
                    &page_num_style,
                ) {
                    Ok(options) => Some(options),
                    Err(message) => {
                        error.set(Some(message));
                        return;
                    }
                }
            } else {
                None
            };
            let metadata =
                (current_operation == Operation::UpdateMetadata).then(|| MetadataUpdate {
                    title: (*meta_title).clone(),
                    author: (*meta_author).clone(),
                    subject: (*meta_subject).clone(),
                    keywords: (*meta_keywords).clone(),
                    creator: (*meta_creator).clone(),
                    producer: (*meta_producer).clone(),
                    clear_xmp: *meta_clear_xmp,
                });
            let redactions = if current_operation == Operation::Redact {
                let regions = (*redaction_regions).clone();
                if regions.is_empty() {
                    error.set(Some(
                        "Desenează sau adaugă cel puțin o zonă de redactare.".to_owned(),
                    ));
                    return;
                }
                regions
            } else {
                Vec::new()
            };
            let compress = CompressOptions {
                strip_metadata: *strip_metadata,
            };
            let render = if current_operation == Operation::RenderPages {
                let dpi = render_dpi.trim().parse::<f32>().unwrap_or(144.0);
                Some(RenderOptions {
                    dpi,
                    max_dimension_px: None,
                    transparent_background: *render_transparent,
                })
            } else {
                None
            };
            let encrypt = if current_operation == Operation::Encrypt {
                if enc_user_pass.is_empty() && enc_owner_pass.is_empty() {
                    error.set(Some(
                        "Introdu cel puțin o parolă User sau o parolă Owner.".to_owned(),
                    ));
                    return;
                }
                Some(EncryptOptions {
                    user_password: (*enc_user_pass).clone(),
                    owner_password: (*enc_owner_pass).clone(),
                    permissions: *enc_permissions,
                })
            } else {
                None
            };
            let decrypt_password =
                (current_operation == Operation::Decrypt).then(|| (*dec_password).clone());
            let sign = if current_operation == Operation::Sign {
                let visible_stamp = if *sign_visible {
                    match parse_rectangle(&sign_stamp_box) {
                        Ok(rectangle) => Some(VisibleSignatureStamp {
                            page: (*sign_stamp_page).max(1),
                            rectangle,
                        }),
                        Err(message) => {
                            error.set(Some(message));
                            return;
                        }
                    }
                } else {
                    None
                };
                Some(SignOptions {
                    signer_name: (*sign_name).clone(),
                    organization: non_empty(&sign_org),
                    reason: non_empty(&sign_reason),
                    location: non_empty(&sign_location),
                    contact_info: None,
                    private_key_pem: non_empty(&sign_key_pem),
                    certificate_pem: non_empty(&sign_cert_pem),
                    visible_stamp,
                })
            } else {
                None
            };
            let trusted_roots_pem = if current_operation == Operation::VerifySignatures {
                non_empty(&verify_roots_pem)
            } else {
                None
            };
            let ann_items = if current_operation == Operation::Annotate {
                let items = (*annotations).clone();
                if items.is_empty() {
                    error.set(Some(
                        "Adaugă cel puțin o adnotare pe pagină (text, highlight, dreptunghi sau desen)."
                            .to_owned(),
                    ));
                    return;
                }
                items
            } else {
                Vec::new()
            };
            let form_fill = if current_operation == Operation::FillForm {
                if form_fields.is_empty() {
                    error.set(Some(
                        "Documentul nu conține câmpuri AcroForm detectate.".to_owned(),
                    ));
                    return;
                }
                Some(FormFillOptions {
                    values: (*form_values).clone(),
                    flatten: *form_flatten,
                })
            } else {
                None
            };
            let effective_operation = if current_operation == Operation::PdfA && *pdfa_validate_only
            {
                Operation::ValidatePdfA
            } else {
                current_operation
            };
            let pdfa = (effective_operation == Operation::PdfA).then(|| PdfAConvertOptions {
                title: non_empty(&pdfa_title),
                author: non_empty(&pdfa_author),
            });
            let compare = (current_operation == Operation::Compare).then_some(*compare_options);
            let comparison_names =
                compare.map(|_| [selected_files[0].name(), selected_files[1].name()]);
            let nup = (current_operation == Operation::Nup).then_some(*nup_options);
            let ocr = (current_operation == Operation::Ocr).then_some(*ocr_options);
            let bookmarks = if current_operation == Operation::SetBookmarks {
                match parse_bookmarks(&bookmark_text) {
                    Ok(entries) => entries,
                    Err(message) => {
                        error.set(Some(message));
                        return;
                    }
                }
            } else {
                Vec::new()
            };
            let input_bytes = total_file_bytes(&selected_files);

            busy.set(true);
            error.set(None);
            process_summary.set(None);
            verify_report.set(None);
            pdfa_report.set(None);
            compare_report.set(None);
            ocr_report.set(None);
            output_preview.set(None);
            revoke_opt_download(&zip_download);
            zip_download.set(None);
            revoke_downloads(&downloads);
            downloads.set(Vec::new());

            let busy = busy.clone();
            let error = error.clone();
            let downloads = downloads.clone();
            let process_summary = process_summary.clone();
            let verify_report = verify_report.clone();
            let pdfa_report = pdfa_report.clone();
            let compare_report = compare_report.clone();
            let ocr_report = ocr_report.clone();
            spawn_local(async move {
                let request = match worker::read_request(
                    effective_operation,
                    selected_files,
                    OperationOptions {
                        ranges,
                        angle_degrees: current_angle,
                        order,
                        rectangle,
                        watermark,
                        compress,
                        images_to_pdf,
                        page_numbers,
                        metadata,
                        redactions,
                        render,
                        encrypt,
                        decrypt_password,
                        sign,
                        trusted_roots_pem,
                        annotations: ann_items,
                        form_fill,
                        pdfa,
                        compare,
                        nup,
                        bookmarks,
                        ocr,
                    },
                )
                .await
                {
                    Ok(request) => request,
                    Err(message) => {
                        busy.set(false);
                        error.set(Some(message));
                        return;
                    }
                };

                let callback_busy = busy.clone();
                let callback_error = error.clone();
                let callback = Callback::from(move |response: Result<WorkerResponse, String>| {
                    callback_busy.set(false);
                    match response {
                        Ok(WorkerResponse::Success {
                            files,
                            duration_ms,
                            operation,
                        }) => {
                            let output = files
                                .into_iter()
                                .filter_map(|file| match file.into_download() {
                                    Ok(file) => Some(file),
                                    Err(message) => {
                                        callback_error.set(Some(message));
                                        None
                                    }
                                })
                                .collect::<Vec<_>>();
                            let output_bytes = output.iter().map(|file| file.size_bytes).sum();
                            process_summary.set(Some(ProcessSummary {
                                duration_ms,
                                input_bytes,
                                output_bytes,
                            }));
                            downloads.set(output);
                            report_telemetry(operation, "success", duration_ms);
                        }
                        Ok(WorkerResponse::Error {
                            message,
                            duration_ms,
                            operation,
                        }) => {
                            callback_error.set(Some(message));
                            report_telemetry(operation, "error", duration_ms);
                        }
                        Ok(WorkerResponse::Verified {
                            report,
                            duration_ms,
                        }) => {
                            verify_report.set(Some((report, duration_ms)));
                            report_telemetry(Operation::VerifySignatures, "success", duration_ms);
                        }
                        Ok(WorkerResponse::OcrCompleted {
                            files,
                            report,
                            duration_ms,
                        }) => {
                            let preview = files
                                .iter()
                                .find(|file| file.name == "ocr-text.txt")
                                .map(|file| {
                                    let bytes = file
                                        .bytes
                                        .subarray(0, file.bytes.length().min(32_768))
                                        .to_vec();
                                    String::from_utf8_lossy(&bytes).into_owned()
                                })
                                .unwrap_or_default();
                            let output = files
                                .into_iter()
                                .filter_map(|file| match file.into_download() {
                                    Ok(file) => Some(file),
                                    Err(message) => {
                                        callback_error.set(Some(message));
                                        None
                                    }
                                })
                                .collect::<Vec<_>>();
                            let output_bytes = output.iter().map(|file| file.size_bytes).sum();
                            process_summary.set(Some(ProcessSummary {
                                duration_ms,
                                input_bytes,
                                output_bytes,
                            }));
                            downloads.set(output);
                            ocr_report.set(Some((report, preview, duration_ms)));
                            report_telemetry(Operation::Ocr, "success", duration_ms);
                        }
                        Ok(WorkerResponse::Compared {
                            files,
                            report,
                            duration_ms,
                        }) => {
                            let output = files
                                .into_iter()
                                .filter_map(|file| match file.into_download() {
                                    Ok(file) => Some(file),
                                    Err(message) => {
                                        callback_error.set(Some(message));
                                        None
                                    }
                                })
                                .collect::<Vec<_>>();
                            let output_bytes = output.iter().map(|file| file.size_bytes).sum();
                            process_summary.set(Some(ProcessSummary {
                                duration_ms,
                                input_bytes,
                                output_bytes,
                            }));
                            downloads.set(output);
                            if let Some(names) = &comparison_names {
                                compare_report.set(Some((report, names.clone(), duration_ms)));
                            }
                            report_telemetry(Operation::Compare, "success", duration_ms);
                        }
                        Ok(WorkerResponse::PdfAConverted {
                            files,
                            report,
                            duration_ms,
                        }) => {
                            let output = files
                                .into_iter()
                                .filter_map(|file| match file.into_download() {
                                    Ok(file) => Some(file),
                                    Err(message) => {
                                        callback_error.set(Some(message));
                                        None
                                    }
                                })
                                .collect::<Vec<_>>();
                            let output_bytes = output.iter().map(|file| file.size_bytes).sum();
                            process_summary.set(Some(ProcessSummary {
                                duration_ms,
                                input_bytes,
                                output_bytes,
                            }));
                            downloads.set(output);
                            pdfa_report.set(Some((report, duration_ms)));
                            report_telemetry(Operation::PdfA, "success", duration_ms);
                        }
                        Ok(WorkerResponse::PdfAValidated {
                            report,
                            duration_ms,
                        }) => {
                            pdfa_report.set(Some((report, duration_ms)));
                            report_telemetry(Operation::ValidatePdfA, "success", duration_ms);
                        }
                        Ok(
                            WorkerResponse::Inspected { .. }
                            | WorkerResponse::FormsInspected { .. },
                        ) => {}
                        Err(message) => callback_error.set(Some(message)),
                    }
                });

                if let Err(message) = worker::dispatch(request, callback) {
                    busy.set(false);
                    error.set(Some(message));
                }
            });
        })
    };

    let on_bundle_zip = {
        let downloads = downloads.clone();
        let operation = operation.clone();
        let zip_download = zip_download.clone();
        let zipping = zipping.clone();
        let error = error.clone();
        Callback::from(move |_| {
            if *zipping {
                return;
            }
            let raw_files = downloads
                .iter()
                .filter_map(|item| item.raw_file.clone())
                .collect::<Vec<_>>();
            if raw_files.len() < 2 {
                return;
            }
            let archive_name = format!("{}-archive.zip", operation.as_label());
            zipping.set(true);
            error.set(None);
            let zip_download = zip_download.clone();
            let zipping = zipping.clone();
            let error = error.clone();
            spawn_local(async move {
                let req = match worker::read_zip_request(archive_name, raw_files).await {
                    Ok(req) => req,
                    Err(msg) => {
                        zipping.set(false);
                        error.set(Some(msg));
                        return;
                    }
                };
                let cb_zipping = zipping.clone();
                let cb_error = error.clone();
                let cb = Callback::from(move |response: Result<WorkerResponse, String>| {
                    cb_zipping.set(false);
                    match response {
                        Ok(WorkerResponse::Success {
                            files, duration_ms, ..
                        }) => {
                            if let Some(first) = files.into_iter().next() {
                                match first.into_download() {
                                    Ok(dl) => {
                                        revoke_opt_download(&zip_download);
                                        zip_download.set(Some(dl));
                                        report_telemetry(
                                            Operation::BundleZip,
                                            "success",
                                            duration_ms,
                                        );
                                    }
                                    Err(msg) => cb_error.set(Some(msg)),
                                }
                            }
                        }
                        Ok(WorkerResponse::Error {
                            message,
                            duration_ms,
                            ..
                        }) => {
                            cb_error.set(Some(message));
                            report_telemetry(Operation::BundleZip, "error", duration_ms);
                        }
                        Ok(_) => {}
                        Err(msg) => cb_error.set(Some(msg)),
                    }
                });
                if let Err(msg) = worker::dispatch(req, cb) {
                    zipping.set(false);
                    error.set(Some(msg));
                }
            });
        })
    };

    let current_tool = seo_for(*operation);
    let is_merge = *operation == Operation::Merge;
    let is_split = *operation == Operation::Split;
    let is_rotate = *operation == Operation::Rotate;
    let is_reorder = *operation == Operation::Reorder;
    let is_crop = *operation == Operation::Crop;
    let is_watermark = *operation == Operation::Watermark;
    let is_extract_text = *operation == Operation::ExtractText;
    let is_extract_images = *operation == Operation::ExtractImages;
    let is_render_pages = *operation == Operation::RenderPages;
    let is_ocr = *operation == Operation::Ocr;
    let is_redact = *operation == Operation::Redact;
    let is_encrypt = *operation == Operation::Encrypt;
    let is_decrypt = *operation == Operation::Decrypt;
    let is_sign = *operation == Operation::Sign;
    let is_verify = *operation == Operation::VerifySignatures;
    let is_annotate = *operation == Operation::Annotate;
    let is_fill_form = *operation == Operation::FillForm;
    let is_pdfa = *operation == Operation::PdfA;
    let is_compare = *operation == Operation::Compare;
    let is_nup = *operation == Operation::Nup;
    let is_bookmarks = *operation == Operation::SetBookmarks;
    let is_flatten = *operation == Operation::Flatten;
    let is_compress = *operation == Operation::Compress;
    let is_delete_pages = *operation == Operation::DeletePages;
    let is_images_to_pdf = *operation == Operation::ImagesToPdf;
    let is_page_numbers = *operation == Operation::PageNumbers;
    let is_metadata = *operation == Operation::UpdateMetadata;
    let accepts_multiple = is_merge || is_images_to_pdf || is_compare;
    let uses_page_ranges = is_split
        || is_delete_pages
        || is_rotate
        || is_crop
        || is_watermark
        || is_extract_text
        || is_extract_images
        || is_page_numbers
        || is_render_pages
        || is_ocr;
    let total_selected_bytes = total_file_bytes(&files);
    let file_summary = if files.is_empty() {
        "Niciun fișier selectat".to_owned()
    } else {
        format!(
            "{} fișier(e) · {} · procesare 100% locală",
            files.len(),
            format_bytes(total_selected_bytes)
        )
    };

    let parsed_selected_pages = doc_info
        .as_ref()
        .map(|info| {
            parse_ranges(&range_text)
                .map(|ranges| expand_ranges(&ranges, info.page_count))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let parsed_order_vec = parse_order(&order_text).unwrap_or_default();
    let preview_media_box = doc_info
        .as_ref()
        .and_then(|info| info.pages.first())
        .map_or(
            PdfRect {
                left: 0.0,
                bottom: 0.0,
                right: 595.0,
                top: 842.0,
            },
            |page| page.media_box,
        );
    let redact_page_count = doc_info.as_ref().map_or(1, |info| info.page_count.max(1));
    let active_redact_page = (*redact_page).clamp(1, redact_page_count);
    let active_redact_media = doc_info
        .as_ref()
        .and_then(|info| info.pages.iter().find(|p| p.number == active_redact_page))
        .map_or(preview_media_box, |page| page.media_box);
    let active_sign_page = (*sign_stamp_page).clamp(1, redact_page_count);
    let active_sign_media = doc_info
        .as_ref()
        .and_then(|info| info.pages.iter().find(|p| p.number == active_sign_page))
        .map_or(preview_media_box, |page| page.media_box);
    let active_ann_page = (*ann_page).clamp(1, redact_page_count);
    let active_ann_media = doc_info
        .as_ref()
        .and_then(|info| info.pages.iter().find(|p| p.number == active_ann_page))
        .map_or(preview_media_box, |page| page.media_box);

    html! {
        <main class="shell">
            <header class="hero">
                <p class="eyebrow">{"RUST · WASM · ZERO-COPY WEB WORKER"}</p>
                <h1>{"PDF Editor"}</h1>
                <p class="lede">
                    {"Transformă documente PDF direct în browser, fără upload. Fișierele se transferă zero-copy către un Web Worker WebAssembly persistent."}
                </p>
            </header>

            <nav class="tool-nav" aria-label="Instrumente PDF">
                {TOOLS.iter().map(|tool| {
                    let is_active = tool.operation == *operation;
                    let target_op = tool.operation;
                    let select_operation = select_operation.clone();
                    let disabled = *busy;
                    let onclick = Callback::from(move |event: MouseEvent| {
                        if event.meta_key() || event.ctrl_key() || event.shift_key() || event.alt_key() {
                            return;
                        }
                        event.prevent_default();
                        if !disabled {
                            select_operation.emit(target_op);
                        }
                    });
                    html! {
                        <a
                            href={tool.path}
                            class={classes!("tool-tab", is_active.then_some("active"))}
                            aria-current={is_active.then_some("page")}
                            onclick={onclick}
                        >
                            {tool.nav_label}
                        </a>
                    }
                }).collect::<Html>()}
            </nav>

            <AuthPanel
                session={(*auth_session).clone()}
                on_session={{
                    let auth_session = auth_session.clone();
                    Callback::from(move |session| auth_session.set(session))
                }}
            />

            <section class="workspace" aria-labelledby="tool-title">
                <div class="section-heading">
                    <div>
                        <p class="step">{"01 / Operație"}</p>
                        <h2 id="tool-title">{current_tool.option_label}</h2>
                    </div>
                    <span class="privacy-pill">{"Local WASM"}</span>
                </div>

                <label class="field-label" for="operation">{"Operație"}</label>
                <select id="operation" onchange={on_operation_change} disabled={*busy}>
                    {TOOLS.iter().map(|tool| html! {
                        <option
                            value={tool.operation.as_label()}
                            selected={*operation == tool.operation}
                        >
                            {tool.option_label}
                        </option>
                    }).collect::<Html>()}
                </select>

                <div
                    class={classes!("upload-zone", (*drag_active).then_some("drag-over"))}
                    ondragover={on_drag_over}
                    ondragleave={on_drag_leave}
                    ondrop={on_drop}
                >
                    <label for="pdf-files" class="upload-label">
                        <span class="upload-icon" aria-hidden="true">{"↗"}</span>
                        <strong>
                            {if is_images_to_pdf {
                                "Trage imagini JPEG/PNG aici sau click pentru selectare"
                            } else if is_compare {
                                "Selectează PDF-ul original și versiunea revizuită"
                            } else if is_merge {
                                "Trage PDF-urile aici sau click pentru selectare"
                            } else {
                                "Trage un PDF aici sau click pentru selectare"
                            }}
                        </strong>
                        <span>{"Drag & drop suportat · max. 256 MiB per operație"}</span>
                    </label>
                    <input
                        id="pdf-files"
                        class="file-input"
                        type="file"
                        accept={if is_images_to_pdf { "image/jpeg,image/png,.jpg,.jpeg,.png" } else { "application/pdf,.pdf" }}
                        multiple={accepts_multiple}
                        onchange={on_files_change}
                        disabled={*busy}
                    />
                    <p class="file-summary">{file_summary}</p>
                </div>

                if !files.is_empty() {
                    <div class="file-queue" aria-label="Fișiere încărcate">
                        <div class="queue-header">
                            <span class="field-label">{"Fișiere pregătite"}</span>
                            <button
                                type="button"
                                class="inline-action"
                                disabled={*busy}
                                onclick={{
                                    let files = files.clone();
                                    let doc_info = doc_info.clone();
                                    Callback::from(move |_| {
                                        files.set(Vec::new());
                                        doc_info.set(None);
                                    })
                                }}
                            >
                                {"Golește lista"}
                            </button>
                        </div>
                        <ul class="queue-list">
                            {files.iter().enumerate().map(|(index, file)| {
                                let count = files.len();
                                let move_up = {
                                    let files = files.clone();
                                    Callback::from(move |_| {
                                        if index > 0 {
                                            let mut next = (*files).clone();
                                            next.swap(index - 1, index);
                                            files.set(next);
                                        }
                                    })
                                };
                                let move_down = {
                                    let files = files.clone();
                                    Callback::from(move |_| {
                                        if index + 1 < count {
                                            let mut next = (*files).clone();
                                            next.swap(index, index + 1);
                                            files.set(next);
                                        }
                                    })
                                };
                                let remove = {
                                    let files = files.clone();
                                    Callback::from(move |_| {
                                        let mut next = (*files).clone();
                                        next.remove(index);
                                        files.set(next);
                                    })
                                };
                                html! {
                                    <li class="queue-item">
                                        <span class="queue-meta">
                                            <strong>{if is_compare {
                                                format!("{} · {}", if index == 0 { "A · Original" } else { "B · Revizuit" }, file.name())
                                            } else {
                                                file.name()
                                            }}</strong>
                                            <small>{format_bytes(file_size_u64(file))}</small>
                                        </span>
                                        <span class="queue-controls">
                                            if accepts_multiple && count > 1 {
                                                <button type="button" class="icon-button" aria-label="Mută sus" disabled={*busy || index == 0} onclick={move_up}>{"↑"}</button>
                                                <button type="button" class="icon-button" aria-label="Mută jos" disabled={*busy || index + 1 == count} onclick={move_down}>{"↓"}</button>
                                            }
                                            <button type="button" class="icon-button" aria-label="Elimină fișierul" disabled={*busy} onclick={remove}>{"×"}</button>
                                        </span>
                                    </li>
                                }
                            }).collect::<Html>()}
                        </ul>
                    </div>
                }

                if *inspecting {
                    <div class="inspector-bar">
                        <span>{"Inspectez structura PDF în worker…"}</span>
                    </div>
                } else if let Some(info) = &*doc_info {
                    <div class="inspector-bar" role="status">
                        <span>{format!("PDF {} · {} pagini", info.pdf_version, info.page_count)}</span>
                        if info.encrypted {
                            <span>{"CRIPTAT"}</span>
                        }
                        if let Some(page) = info.pages.first() {
                            <span>{format!("Pag. 1: {:.0}×{:.0} pt", page.width, page.height)}</span>
                        }
                        if info.has_acroform || info.widget_count > 0 {
                            <span>{format!("Formular: {} câmpuri", info.widget_count)}</span>
                        }
                        if let Some(title) = &info.metadata.title {
                            <span class="inspector-title">{format!("Titlu: {title}")}</span>
                        }
                    </div>
                    if info.encrypted && !is_decrypt && let Some(locked_file) = files.first().cloned() {
                        <div class="encrypted-banner" role="status">
                            <span>{"Acest PDF este protejat cu parolă / restricții. Deblochează-l local înainte de editare."}</span>
                            <button
                                type="button"
                                class="inline-action"
                                onclick={{
                                    let chain_pdf_to = chain_pdf_to.clone();
                                    Callback::from(move |_| chain_pdf_to.emit((Operation::Decrypt, locked_file.clone())))
                                }}
                            >
                                {"Deblochează acum →"}
                            </button>
                        </div>
                    }
                }

                if uses_page_ranges {
                    if let Some(info) = &*doc_info {
                        <PageSelectorGrid
                            pages={info.pages.clone()}
                            selected={parsed_selected_pages}
                            thumbnails={(*page_thumbnails).clone()}
                            disabled={*busy}
                            on_change={{
                                let range_text = range_text.clone();
                                Callback::from(move |selected: BTreeSet<u32>| {
                                    range_text.set(pages_to_range_string(&selected));
                                })
                            }}
                        />
                    }

                    <div class="range-field">
                        <label class="field-label" for="ranges">
                            {if is_rotate {
                                "Pagini de rotit"
                            } else if is_crop {
                                "Pagini de decupat"
                            } else if is_watermark {
                                "Pagini pentru watermark"
                            } else if is_extract_text {
                                "Pagini pentru extragerea textului"
                            } else if is_extract_images {
                                "Pagini pentru extragerea imaginilor"
                            } else if is_ocr {
                                "Pagini pentru OCR"
                            } else if is_render_pages {
                                "Pagini de randat ca PNG"
                            } else if is_delete_pages {
                                "Pagini de șters"
                            } else if is_page_numbers {
                                "Pagini de numerotat"
                            } else {
                                "Intervale de pagini"
                            }}
                        </label>
                        <input
                            id="ranges"
                            type="text"
                            value={(*range_text).clone()}
                            oninput={on_range_change}
                            placeholder={if is_split || is_delete_pages {
                                "1-3, 5, 8-10"
                            } else {
                                "Gol = toate paginile; ex. 1-3, 5"
                            }}
                            disabled={*busy}
                        />
                        <small>
                            {if is_delete_pages {
                                "Selectează vizual mai sus sau scrie intervale. Cel puțin o pagină trebuie să rămână."
                            } else if is_split {
                                "Intervalele sunt inclusive și numerotate de la 1."
                            } else {
                                "Lasă gol pentru toate paginile sau dă click pe paginile din grila vizuală."
                            }}
                        </small>
                    </div>
                }

                if is_rotate {
                    <div class="range-field">
                        <label class="field-label" for="angle">{"Rotație în sens orar"}</label>
                        <select id="angle" onchange={on_angle_change} disabled={*busy}>
                            <option value="90" selected={*angle_degrees == 90}>{"90°"}</option>
                            <option value="180" selected={*angle_degrees == 180}>{"180°"}</option>
                            <option value="270" selected={*angle_degrees == 270}>{"270°"}</option>
                        </select>
                    </div>
                }

                if is_reorder {
                    if let Some(info) = &*doc_info {
                        <ReorderGrid
                            pages={info.pages.clone()}
                            order={parsed_order_vec}
                            thumbnails={(*page_thumbnails).clone()}
                            disabled={*busy}
                            on_change={{
                                let order_text = order_text.clone();
                                Callback::from(move |next_order: Vec<u32>| {
                                    order_text.set(
                                        next_order
                                            .into_iter()
                                            .map(|n| n.to_string())
                                            .collect::<Vec<_>>()
                                            .join(", "),
                                    );
                                })
                            }}
                        />
                    }
                    <div class="range-field">
                        <div class="field-row">
                            <label class="field-label" for="page-order">{"Noua ordine a paginilor"}</label>
                            if let Some(info) = &*doc_info
                                && info.page_count > 1
                                && info.page_count <= 200
                            {
                                <button
                                    type="button"
                                    class="inline-action"
                                    disabled={*busy}
                                    onclick={{
                                        let order_text = order_text.clone();
                                        let count = info.page_count;
                                        Callback::from(move |_| {
                                            order_text.set(reversed_order(count));
                                        })
                                    }}
                                >
                                    {"Inversează ordinea"}
                                </button>
                            }
                        </div>
                        <input
                            id="page-order"
                            type="text"
                            value={(*order_text).clone()}
                            oninput={{
                                let order_text = order_text.clone();
                                Callback::from(move |event: InputEvent| {
                                    let input = event.target_unchecked_into::<HtmlInputElement>();
                                    order_text.set(input.value());
                                })
                            }}
                            placeholder="Exemplu pentru 4 pagini: 4, 2, 1, 3"
                            disabled={*busy}
                        />
                        <small>{"Include fiecare pagină exact o dată."}</small>
                    </div>
                }

                if is_crop {
                    <div class="range-field">
                        <div class="field-row">
                            <label class="field-label" for="crop-box">{"CropBox în puncte PDF"}</label>
                            <div class="preset-row">
                                <button
                                    type="button"
                                    class="inline-action"
                                    disabled={*busy}
                                    onclick={{
                                        let crop_text = crop_text.clone();
                                        let media = preview_media_box;
                                        Callback::from(move |_| {
                                            let inset = 36.0_f32;
                                            if media.right - media.left > inset * 2.0
                                                && media.top - media.bottom > inset * 2.0
                                            {
                                                crop_text.set(format!(
                                                    "{:.0}, {:.0}, {:.0}, {:.0}",
                                                    media.left + inset,
                                                    media.bottom + inset,
                                                    media.right - inset,
                                                    media.top - inset
                                                ));
                                            }
                                        })
                                    }}
                                >
                                    {"Taie 36 pt"}
                                </button>
                                <button
                                    type="button"
                                    class="inline-action"
                                    disabled={*busy}
                                    onclick={{
                                        let crop_text = crop_text.clone();
                                        let media = preview_media_box;
                                        Callback::from(move |_| {
                                            crop_text.set(format!(
                                                "{:.0}, {:.0}, {:.0}, {:.0}",
                                                media.left, media.bottom, media.right, media.top
                                            ));
                                        })
                                    }}
                                >
                                    {"Pagină completă"}
                                </button>
                            </div>
                        </div>
                        <input
                            id="crop-box"
                            type="text"
                            value={(*crop_text).clone()}
                            oninput={{
                                let crop_text = crop_text.clone();
                                Callback::from(move |event: InputEvent| {
                                    let input = event.target_unchecked_into::<HtmlInputElement>();
                                    crop_text.set(input.value());
                                })
                            }}
                            placeholder="left, bottom, right, top"
                            disabled={*busy}
                        />
                        <small>{"Coordonate PDF: colț stânga-jos și colț dreapta-sus. Dreptunghiul trebuie să încapă în fiecare pagină."}</small>
                        <CropPreview
                            media_box={preview_media_box}
                            crop_box={parse_rectangle(&crop_text).ok()}
                            preview_image={(*active_preview_url).clone()}
                            disabled={*busy}
                            on_change={{
                                let crop_text = crop_text.clone();
                                Callback::from(move |rect: PdfRect| {
                                    crop_text.set(format!(
                                        "{:.0}, {:.0}, {:.0}, {:.0}",
                                        rect.left, rect.bottom, rect.right, rect.top
                                    ));
                                })
                            }}
                        />
                    </div>
                }

                if is_watermark {
                    <div class="range-field">
                        <div class="field-row">
                            <label class="field-label" for="watermark-text">{"Text watermark (Unicode / diacritice)"}</label>
                            <div class="preset-row">
                                <button
                                    type="button"
                                    class="inline-action"
                                    disabled={*busy}
                                    onclick={{
                                        let watermark_geometry = watermark_geometry.clone();
                                        let media = preview_media_box;
                                        Callback::from(move |_| {
                                            let cx = media.left + (media.right - media.left) * 0.16;
                                            let cy = media.bottom + (media.top - media.bottom) * 0.42;
                                            watermark_geometry.set(format!("{cx:.0}, {cy:.0}, 48, 35, 0.25"));
                                        })
                                    }}
                                >
                                    {"Centru diagonal"}
                                </button>
                                <button
                                    type="button"
                                    class="inline-action"
                                    disabled={*busy}
                                    onclick={{
                                        let watermark_geometry = watermark_geometry.clone();
                                        let media = preview_media_box;
                                        Callback::from(move |_| {
                                            let x = media.left + 36.0;
                                            let y = (media.top - 48.0).max(media.bottom + 24.0);
                                            watermark_geometry.set(format!("{x:.0}, {y:.0}, 20, 0, 0.45"));
                                        })
                                    }}
                                >
                                    {"Sus-stânga"}
                                </button>
                                <button
                                    type="button"
                                    class="inline-action"
                                    disabled={*busy}
                                    onclick={{
                                        let watermark_geometry = watermark_geometry.clone();
                                        let media = preview_media_box;
                                        Callback::from(move |_| {
                                            let x = media.left + (media.right - media.left) * 0.55;
                                            let y = media.bottom + 32.0;
                                            watermark_geometry.set(format!("{x:.0}, {y:.0}, 18, 0, 0.45"));
                                        })
                                    }}
                                >
                                    {"Jos-dreapta"}
                                </button>
                            </div>
                        </div>
                        <input
                            id="watermark-text"
                            type="text"
                            value={(*watermark_text).clone()}
                            oninput={{
                                let watermark_text = watermark_text.clone();
                                Callback::from(move |event: InputEvent| {
                                    let input = event.target_unchecked_into::<HtmlInputElement>();
                                    watermark_text.set(input.value());
                                })
                            }}
                            maxlength="256"
                            disabled={*busy}
                        />
                        <label class="field-label" for="watermark-options">{"x, y, mărime, rotație, opacitate"}</label>
                        <input
                            id="watermark-options"
                            type="text"
                            value={(*watermark_geometry).clone()}
                            oninput={{
                                let watermark_geometry = watermark_geometry.clone();
                                Callback::from(move |event: InputEvent| {
                                    let input = event.target_unchecked_into::<HtmlInputElement>();
                                    watermark_geometry.set(input.value());
                                })
                            }}
                            placeholder="72, 400, 48, 30, 0.25"
                            disabled={*busy}
                        />
                        <small>{"Suportă diacritice românești (ă, â, î, ș, ț), simboluri europene și font TrueType subset embedded."}</small>
                        <WatermarkPreview
                            media_box={preview_media_box}
                            options={parse_watermark(&watermark_text, &watermark_geometry).ok()}
                            preview_image={(*active_preview_url).clone()}
                            disabled={*busy}
                            on_move={{
                                let watermark_geometry = watermark_geometry.clone();
                                Callback::from(move |(nx, ny): (f32, f32)| {
                                    let tail = watermark_geometry
                                        .split(',')
                                        .skip(2)
                                        .map(str::trim)
                                        .collect::<Vec<_>>();
                                    if tail.len() == 3 {
                                        watermark_geometry.set(format!(
                                            "{nx:.0}, {ny:.0}, {}, {}, {}",
                                            tail[0], tail[1], tail[2]
                                        ));
                                    } else {
                                        watermark_geometry.set(format!("{nx:.0}, {ny:.0}, 48, 30, 0.25"));
                                    }
                                })
                            }}
                        />
                    </div>
                }

                if is_images_to_pdf {
                    <div class="two-col-fields">
                        <div class="range-field">
                            <label class="field-label" for="image-page-size">{"Format pagină"}</label>
                            <select
                                id="image-page-size"
                                disabled={*busy}
                                onchange={{
                                    let image_page_size = image_page_size.clone();
                                    Callback::from(move |event: Event| {
                                        let input = event.target_unchecked_into::<HtmlSelectElement>();
                                        image_page_size.set(ImagePageSize::from_label(&input.value()));
                                    })
                                }}
                            >
                                <option value="fit_a4" selected={*image_page_size == ImagePageSize::FitA4}>{"A4 (auto portret / peisaj)"}</option>
                                <option value="fit_letter" selected={*image_page_size == ImagePageSize::FitLetter}>{"US Letter (auto orientare)"}</option>
                                <option value="original" selected={*image_page_size == ImagePageSize::Original}>{"Dimensiune originală (1 px = 1 pt)"}</option>
                            </select>
                        </div>
                        <div class="range-field">
                            <label class="field-label" for="image-margin">{"Margine (pt)"}</label>
                            <input
                                id="image-margin"
                                type="text"
                                value={(*image_margin).clone()}
                                oninput={{
                                    let image_margin = image_margin.clone();
                                    Callback::from(move |event: InputEvent| {
                                        let input = event.target_unchecked_into::<HtmlInputElement>();
                                        image_margin.set(input.value());
                                    })
                                }}
                                placeholder="24"
                                disabled={*busy || *image_page_size == ImagePageSize::Original}
                            />
                        </div>
                    </div>
                }

                if is_page_numbers {
                    <div class="two-col-fields">
                        <div class="range-field">
                            <label class="field-label" for="page-num-template">{"Șablon text ({page}, {total})"}</label>
                            <input
                                id="page-num-template"
                                type="text"
                                value={(*page_num_template).clone()}
                                oninput={{
                                    let page_num_template = page_num_template.clone();
                                    Callback::from(move |event: InputEvent| {
                                        let input = event.target_unchecked_into::<HtmlInputElement>();
                                        page_num_template.set(input.value());
                                    })
                                }}
                                placeholder="Pagina {page} / {total}"
                                disabled={*busy}
                            />
                        </div>
                        <div class="range-field">
                            <label class="field-label" for="page-num-position">{"Poziție"}</label>
                            <select
                                id="page-num-position"
                                disabled={*busy}
                                onchange={{
                                    let page_num_position = page_num_position.clone();
                                    Callback::from(move |event: Event| {
                                        let input = event.target_unchecked_into::<HtmlSelectElement>();
                                        page_num_position.set(PageNumberPosition::from_label(&input.value()));
                                    })
                                }}
                            >
                                <option value="bottom_center" selected={*page_num_position == PageNumberPosition::BottomCenter}>{"Jos · centru"}</option>
                                <option value="bottom_right" selected={*page_num_position == PageNumberPosition::BottomRight}>{"Jos · dreapta"}</option>
                                <option value="bottom_left" selected={*page_num_position == PageNumberPosition::BottomLeft}>{"Jos · stânga"}</option>
                                <option value="top_center" selected={*page_num_position == PageNumberPosition::TopCenter}>{"Sus · centru"}</option>
                                <option value="top_right" selected={*page_num_position == PageNumberPosition::TopRight}>{"Sus · dreapta"}</option>
                                <option value="top_left" selected={*page_num_position == PageNumberPosition::TopLeft}>{"Sus · stânga"}</option>
                            </select>
                        </div>
                    </div>
                    <div class="two-col-fields">
                        <div class="range-field">
                            <label class="field-label" for="page-num-start">{"Număr de start"}</label>
                            <input
                                id="page-num-start"
                                type="text"
                                value={(*page_num_start).clone()}
                                oninput={{
                                    let page_num_start = page_num_start.clone();
                                    Callback::from(move |event: InputEvent| {
                                        let input = event.target_unchecked_into::<HtmlInputElement>();
                                        page_num_start.set(input.value());
                                    })
                                }}
                                placeholder="1"
                                disabled={*busy}
                            />
                        </div>
                        <div class="range-field">
                            <label class="field-label" for="page-num-style">{"mărime, margine, opacitate"}</label>
                            <input
                                id="page-num-style"
                                type="text"
                                value={(*page_num_style).clone()}
                                oninput={{
                                    let page_num_style = page_num_style.clone();
                                    Callback::from(move |event: InputEvent| {
                                        let input = event.target_unchecked_into::<HtmlInputElement>();
                                        page_num_style.set(input.value());
                                    })
                                }}
                                placeholder="11, 28, 0.85"
                                disabled={*busy}
                            />
                        </div>
                    </div>
                }

                if is_metadata {
                    <div class="two-col-fields">
                        <div class="range-field">
                            <label class="field-label" for="meta-title">{"Titlu"}</label>
                            <input id="meta-title" type="text" value={(*meta_title).clone()} disabled={*busy}
                                oninput={{
                                    let meta_title = meta_title.clone();
                                    Callback::from(move |event: InputEvent| meta_title.set(event.target_unchecked_into::<HtmlInputElement>().value()))
                                }} />
                        </div>
                        <div class="range-field">
                            <label class="field-label" for="meta-author">{"Autor"}</label>
                            <input id="meta-author" type="text" value={(*meta_author).clone()} disabled={*busy}
                                oninput={{
                                    let meta_author = meta_author.clone();
                                    Callback::from(move |event: InputEvent| meta_author.set(event.target_unchecked_into::<HtmlInputElement>().value()))
                                }} />
                        </div>
                        <div class="range-field">
                            <label class="field-label" for="meta-subject">{"Subiect"}</label>
                            <input id="meta-subject" type="text" value={(*meta_subject).clone()} disabled={*busy}
                                oninput={{
                                    let meta_subject = meta_subject.clone();
                                    Callback::from(move |event: InputEvent| meta_subject.set(event.target_unchecked_into::<HtmlInputElement>().value()))
                                }} />
                        </div>
                        <div class="range-field">
                            <label class="field-label" for="meta-keywords">{"Cuvinte cheie"}</label>
                            <input id="meta-keywords" type="text" value={(*meta_keywords).clone()} disabled={*busy}
                                oninput={{
                                    let meta_keywords = meta_keywords.clone();
                                    Callback::from(move |event: InputEvent| meta_keywords.set(event.target_unchecked_into::<HtmlInputElement>().value()))
                                }} />
                        </div>
                        <div class="range-field">
                            <label class="field-label" for="meta-creator">{"Creator"}</label>
                            <input id="meta-creator" type="text" value={(*meta_creator).clone()} disabled={*busy}
                                oninput={{
                                    let meta_creator = meta_creator.clone();
                                    Callback::from(move |event: InputEvent| meta_creator.set(event.target_unchecked_into::<HtmlInputElement>().value()))
                                }} />
                        </div>
                        <div class="range-field">
                            <label class="field-label" for="meta-producer">{"Producer"}</label>
                            <input id="meta-producer" type="text" value={(*meta_producer).clone()} disabled={*busy}
                                oninput={{
                                    let meta_producer = meta_producer.clone();
                                    Callback::from(move |event: InputEvent| meta_producer.set(event.target_unchecked_into::<HtmlInputElement>().value()))
                                }} />
                        </div>
                    </div>
                    <div class="range-field">
                        <label class="checkbox-row" for="meta-clear-xmp">
                            <input
                                id="meta-clear-xmp"
                                type="checkbox"
                                checked={*meta_clear_xmp}
                                disabled={*busy}
                                onchange={{
                                    let meta_clear_xmp = meta_clear_xmp.clone();
                                    Callback::from(move |event: Event| {
                                        meta_clear_xmp.set(event.target_unchecked_into::<HtmlInputElement>().checked());
                                    })
                                }}
                            />
                            <span>{"Elimină stream-ul XMP /Metadata vechi (previne metadate reziduale)"}</span>
                        </label>
                        <small>{"Lasă un câmp gol pentru a-l șterge din dicționarul /Info. Suportă UTF-16BE cu diacritice."}</small>
                    </div>
                }

                if is_compress {
                    <div class="range-field">
                        <label class="checkbox-row" for="strip-metadata">
                            <input
                                id="strip-metadata"
                                type="checkbox"
                                checked={*strip_metadata}
                                onchange={on_strip_metadata_change}
                                disabled={*busy}
                            />
                            <span>{"Elimină metadatele documentului (/Info și XMP /Metadata)"}</span>
                        </label>
                        <small>{"Comprimă lossless stream-urile PDF și elimină obiectele nefolosite fără a mări stream-urile mici."}</small>
                    </div>
                }

                if is_redact {
                    <div class="range-field">
                        <div class="field-row">
                            <label class="field-label" for="redact-page-select">{"Redactare permanentă (șterge conținutul real)"}</label>
                            <div class="preset-row">
                                <button
                                    type="button"
                                    class="inline-action"
                                    disabled={*busy}
                                    onclick={{
                                        let redaction_regions = redaction_regions.clone();
                                        let media = active_redact_media;
                                        Callback::from(move |_| {
                                            let mut next = (*redaction_regions).clone();
                                            next.push(RedactionRegion {
                                                page: active_redact_page,
                                                rectangle: PdfRect {
                                                    left: media.left + 24.0,
                                                    bottom: (media.top - 72.0).max(media.bottom + 12.0),
                                                    right: (media.right - 24.0).max(media.left + 36.0),
                                                    top: media.top - 12.0,
                                                },
                                            });
                                            redaction_regions.set(next);
                                        })
                                    }}
                                >
                                    {"+ Antet (sus)"}
                                </button>
                                <button
                                    type="button"
                                    class="inline-action"
                                    disabled={*busy}
                                    onclick={{
                                        let redaction_regions = redaction_regions.clone();
                                        let media = active_redact_media;
                                        Callback::from(move |_| {
                                            let mut next = (*redaction_regions).clone();
                                            next.push(RedactionRegion {
                                                page: active_redact_page,
                                                rectangle: PdfRect {
                                                    left: media.left + 24.0,
                                                    bottom: media.bottom + 12.0,
                                                    right: (media.right - 24.0).max(media.left + 36.0),
                                                    top: (media.bottom + 64.0).min(media.top - 12.0),
                                                },
                                            });
                                            redaction_regions.set(next);
                                        })
                                    }}
                                >
                                    {"+ Subsol (jos)"}
                                </button>
                                if !redaction_regions.is_empty() {
                                    <button
                                        type="button"
                                        class="inline-action"
                                        disabled={*busy}
                                        onclick={{
                                            let redaction_regions = redaction_regions.clone();
                                            Callback::from(move |_| redaction_regions.set(Vec::new()))
                                        }}
                                    >
                                        {"Șterge toate"}
                                    </button>
                                }
                            </div>
                        </div>
                        <div class="two-col-fields">
                            <div class="range-field">
                                <label class="field-label" for="redact-page-select">{"Pagina activă"}</label>
                                <select
                                    id="redact-page-select"
                                    disabled={*busy}
                                    onchange={{
                                        let redact_page = redact_page.clone();
                                        Callback::from(move |event: Event| {
                                            let val = event.target_unchecked_into::<HtmlSelectElement>().value();
                                            redact_page.set(val.parse::<u32>().unwrap_or(1));
                                        })
                                    }}
                                >
                                    {(1..=redact_page_count.min(200)).map(|num| html! {
                                        <option value={num.to_string()} selected={num == active_redact_page}>
                                            {format!("Pagina {num}")}
                                        </option>
                                    }).collect::<Html>()}
                                </select>
                            </div>
                            <div class="range-field">
                                <div class="field-row">
                                    <label class="field-label" for="redact-manual-box">{"Zonă manuală (l, b, r, t)"}</label>
                                    <button
                                        type="button"
                                        class="inline-action"
                                        disabled={*busy}
                                        onclick={{
                                            let redact_box_text = redact_box_text.clone();
                                            let redaction_regions = redaction_regions.clone();
                                            let error = error.clone();
                                            Callback::from(move |_| {
                                                match parse_rectangle(&redact_box_text) {
                                                    Ok(rectangle) => {
                                                        let mut next = (*redaction_regions).clone();
                                                        next.push(RedactionRegion { page: active_redact_page, rectangle });
                                                        redaction_regions.set(next);
                                                        error.set(None);
                                                    }
                                                    Err(message) => error.set(Some(message)),
                                                }
                                            })
                                        }}
                                    >
                                        {"+ Adaugă zona"}
                                    </button>
                                </div>
                                <input
                                    id="redact-manual-box"
                                    type="text"
                                    value={(*redact_box_text).clone()}
                                    disabled={*busy}
                                    oninput={{
                                        let redact_box_text = redact_box_text.clone();
                                        Callback::from(move |event: InputEvent| {
                                            redact_box_text.set(event.target_unchecked_into::<HtmlInputElement>().value());
                                        })
                                    }}
                                />
                            </div>
                        </div>
                        <RedactPreview
                            page_number={active_redact_page}
                            media_box={active_redact_media}
                            regions={(*redaction_regions).clone()}
                            preview_image={(*active_preview_url).clone()}
                            disabled={*busy}
                            on_add_region={{
                                let redaction_regions = redaction_regions.clone();
                                Callback::from(move |region: RedactionRegion| {
                                    let mut next = (*redaction_regions).clone();
                                    next.push(region);
                                    redaction_regions.set(next);
                                })
                            }}
                        />
                        if !redaction_regions.is_empty() {
                            <ul class="queue-list">
                                {redaction_regions.iter().enumerate().map(|(index, region)| {
                                    let remove = {
                                        let redaction_regions = redaction_regions.clone();
                                        Callback::from(move |_| {
                                            let mut next = (*redaction_regions).clone();
                                            next.remove(index);
                                            redaction_regions.set(next);
                                        })
                                    };
                                    html! {
                                        <li class="queue-item">
                                            <span class="queue-meta">
                                                <strong>{format!("Pag. {}", region.page)}</strong>
                                                <small>{format!(
                                                    "[{:.0}, {:.0}, {:.0}, {:.0}]",
                                                    region.rectangle.left,
                                                    region.rectangle.bottom,
                                                    region.rectangle.right,
                                                    region.rectangle.top
                                                )}</small>
                                            </span>
                                            <button type="button" class="icon-button" aria-label="Elimină zona" disabled={*busy} onclick={remove}>{"×"}</button>
                                        </li>
                                    }
                                }).collect::<Html>()}
                            </ul>
                        }
                        <small>{"Elimină fizic textul, Form/Image XObjects și adnotările care intersectează zonele selectate, apoi aplică bare negre opace și elimină obiectele orfane."}</small>
                    </div>
                }

                if is_render_pages {
                    <RenderPagesPanel
                        dpi={(*render_dpi).clone()}
                        transparent={*render_transparent}
                        disabled={*busy}
                        on_dpi={{
                            let render_dpi = render_dpi.clone();
                            Callback::from(move |val| render_dpi.set(val))
                        }}
                        on_transparent={{
                            let render_transparent = render_transparent.clone();
                            Callback::from(move |val| render_transparent.set(val))
                        }}
                    />
                }

                if is_encrypt {
                    <EncryptPanel
                        user_password={(*enc_user_pass).clone()}
                        owner_password={(*enc_owner_pass).clone()}
                        permissions={*enc_permissions}
                        disabled={*busy}
                        on_user_password={{
                            let enc_user_pass = enc_user_pass.clone();
                            Callback::from(move |val| enc_user_pass.set(val))
                        }}
                        on_owner_password={{
                            let enc_owner_pass = enc_owner_pass.clone();
                            Callback::from(move |val| enc_owner_pass.set(val))
                        }}
                        on_permissions={{
                            let enc_permissions = enc_permissions.clone();
                            Callback::from(move |val| enc_permissions.set(val))
                        }}
                    />
                }

                if is_decrypt {
                    <DecryptPanel
                        password={(*dec_password).clone()}
                        disabled={*busy}
                        on_password={{
                            let dec_password = dec_password.clone();
                            Callback::from(move |val| dec_password.set(val))
                        }}
                    />
                }

                if is_sign {
                    <SignPanel
                        signer_name={(*sign_name).clone()}
                        organization={(*sign_org).clone()}
                        reason={(*sign_reason).clone()}
                        location={(*sign_location).clone()}
                        private_key_pem={(*sign_key_pem).clone()}
                        certificate_pem={(*sign_cert_pem).clone()}
                        visible_stamp={*sign_visible}
                        stamp_page={active_sign_page}
                        page_count={redact_page_count}
                        stamp_box_text={(*sign_stamp_box).clone()}
                        parsed_stamp_rect={parse_rectangle(&sign_stamp_box).ok()}
                        media_box={active_sign_media}
                        preview_image={(*active_preview_url).clone()}
                        disabled={*busy}
                        on_signer_name={{
                            let sign_name = sign_name.clone();
                            Callback::from(move |val| sign_name.set(val))
                        }}
                        on_organization={{
                            let sign_org = sign_org.clone();
                            Callback::from(move |val| sign_org.set(val))
                        }}
                        on_reason={{
                            let sign_reason = sign_reason.clone();
                            Callback::from(move |val| sign_reason.set(val))
                        }}
                        on_location={{
                            let sign_location = sign_location.clone();
                            Callback::from(move |val| sign_location.set(val))
                        }}
                        on_private_key_pem={{
                            let sign_key_pem = sign_key_pem.clone();
                            Callback::from(move |val| sign_key_pem.set(val))
                        }}
                        on_certificate_pem={{
                            let sign_cert_pem = sign_cert_pem.clone();
                            Callback::from(move |val| sign_cert_pem.set(val))
                        }}
                        on_visible_stamp={{
                            let sign_visible = sign_visible.clone();
                            Callback::from(move |val| sign_visible.set(val))
                        }}
                        on_stamp_page={{
                            let sign_stamp_page = sign_stamp_page.clone();
                            Callback::from(move |val| sign_stamp_page.set(val))
                        }}
                        on_stamp_box_text={{
                            let sign_stamp_box = sign_stamp_box.clone();
                            Callback::from(move |val| sign_stamp_box.set(val))
                        }}
                    />
                }

                if is_verify {
                    <VerifyInputPanel
                        trusted_roots_pem={(*verify_roots_pem).clone()}
                        disabled={*busy}
                        on_trusted_roots={{
                            let verify_roots_pem = verify_roots_pem.clone();
                            Callback::from(move |val| verify_roots_pem.set(val))
                        }}
                    />
                }

                if is_annotate {
                    <AnnotatePanel
                        page_number={active_ann_page}
                        page_count={redact_page_count}
                        media_box={active_ann_media}
                        mode={*ann_mode}
                        text_value={(*ann_text).clone()}
                        font_size={*ann_font_size}
                        stroke_width={*ann_stroke}
                        color_rgb={*ann_color}
                        annotations={(*annotations).clone()}
                        preview_image={(*active_preview_url).clone()}
                        disabled={*busy}
                        on_page={{
                            let ann_page = ann_page.clone();
                            Callback::from(move |p| ann_page.set(p))
                        }}
                        on_mode={{
                            let ann_mode = ann_mode.clone();
                            let ann_color = ann_color.clone();
                            Callback::from(move |mode: AnnotateToolMode| {
                                if mode == AnnotateToolMode::Highlight {
                                    ann_color.set([1.0, 0.93, 0.22]);
                                } else if ann_color[0] > 0.95 && ann_color[1] > 0.85 {
                                    ann_color.set([0.08, 0.28, 0.72]);
                                }
                                ann_mode.set(mode);
                            })
                        }}
                        on_text={{
                            let ann_text = ann_text.clone();
                            Callback::from(move |v| ann_text.set(v))
                        }}
                        on_font_size={{
                            let ann_font_size = ann_font_size.clone();
                            Callback::from(move |v| ann_font_size.set(v))
                        }}
                        on_stroke_width={{
                            let ann_stroke = ann_stroke.clone();
                            Callback::from(move |v| ann_stroke.set(v))
                        }}
                        on_color={{
                            let ann_color = ann_color.clone();
                            Callback::from(move |c| ann_color.set(c))
                        }}
                        on_add={{
                            let annotations = annotations.clone();
                            Callback::from(move |item: AnnotationItem| {
                                let mut next = (*annotations).clone();
                                next.push(item);
                                annotations.set(next);
                            })
                        }}
                        on_undo={{
                            let annotations = annotations.clone();
                            Callback::from(move |()| {
                                let mut next = (*annotations).clone();
                                next.pop();
                                annotations.set(next);
                            })
                        }}
                        on_clear={{
                            let annotations = annotations.clone();
                            Callback::from(move |()| annotations.set(Vec::new()))
                        }}
                        on_remove={{
                            let annotations = annotations.clone();
                            Callback::from(move |idx: usize| {
                                let mut next = (*annotations).clone();
                                if idx < next.len() {
                                    next.remove(idx);
                                    annotations.set(next);
                                }
                            })
                        }}
                    />
                }

                if is_fill_form {
                    <FillFormPanel
                        fields={(*form_fields).clone()}
                        values={(*form_values).clone()}
                        flatten={*form_flatten}
                        loading={*forms_loading}
                        has_file={!files.is_empty()}
                        disabled={*busy}
                        on_change_value={{
                            let form_values = form_values.clone();
                            Callback::from(move |(k, v): (String, String)| {
                                let mut next = (*form_values).clone();
                                next.insert(k, v);
                                form_values.set(next);
                            })
                        }}
                        on_flatten={{
                            let form_flatten = form_flatten.clone();
                            Callback::from(move |v| form_flatten.set(v))
                        }}
                    />
                }

                if is_ocr {
                    <OcrPanel options={*ocr_options} disabled={*busy} on_change={{
                        let ocr_options = ocr_options.clone();
                        Callback::from(move |options| ocr_options.set(options))
                    }} />
                }
                if is_compare {
                    <ComparePanel options={*compare_options} disabled={*busy} on_change={{
                        let compare_options = compare_options.clone();
                        Callback::from(move |options| compare_options.set(options))
                    }} />
                }
                if is_nup {
                    <NupPanel options={*nup_options} disabled={*busy} on_change={{
                        let nup_options = nup_options.clone();
                        Callback::from(move |options| nup_options.set(options))
                    }} />
                }
                if is_bookmarks {
                    <BookmarksPanel text={(*bookmark_text).clone()} disabled={*busy}
                        page_count={doc_info.as_ref().map(|info| info.page_count)}
                        on_change={{
                            let bookmark_text = bookmark_text.clone();
                            Callback::from(move |text| bookmark_text.set(text))
                        }} />
                }
                if is_pdfa {
                    <PdfAPanel
                        validate_only={*pdfa_validate_only}
                        title={(*pdfa_title).clone()}
                        author={(*pdfa_author).clone()}
                        disabled={*busy}
                        on_validate_only={{
                            let pdfa_validate_only = pdfa_validate_only.clone();
                            Callback::from(move |v| pdfa_validate_only.set(v))
                        }}
                        on_title={{
                            let pdfa_title = pdfa_title.clone();
                            Callback::from(move |v| pdfa_title.set(v))
                        }}
                        on_author={{
                            let pdfa_author = pdfa_author.clone();
                            Callback::from(move |v| pdfa_author.set(v))
                        }}
                    />
                }

                if is_flatten {
                    <div class="notice">
                        {"Câmpurile de formular AcroForm (inclusiv appearance matrices complexe) sunt transformate în conținut permanent. Linkurile și comentariile rămân adnotări."}
                    </div>
                }

                <button class="process-button" onclick={on_process} disabled={*busy || files.is_empty() || (is_compare && files.len() != 2)}>
                    if *busy {
                        <span class="spinner" aria-hidden="true"></span>
                        {"Procesez în worker…"}
                    } else if is_bookmarks && bookmark_text.trim().is_empty() {
                        {"Elimină semnele de carte"}
                    } else if is_pdfa && *pdfa_validate_only {
                        {"Validează conformitate PDF/A-2b"}
                    } else {
                        {current_tool.action_label}
                    }
                </button>

                if let Some(message) = &*error {
                    <div class="notice error" role="alert">{message}</div>
                }

                if let Some((report, duration_ms)) = &*verify_report {
                    <VerifyReportPanel report={report.clone()} duration_ms={*duration_ms} />
                }

                if let Some((report, duration_ms)) = &*pdfa_report {
                    <PdfAReportPanel report={report.clone()} duration_ms={*duration_ms} />
                }

                if is_compare && let Some((report, names, duration_ms)) = &*compare_report {
                    <CompareReportPanel report={report.clone()} names={names.clone()} duration_ms={*duration_ms} />
                }
                if is_ocr && let Some((report, preview, duration_ms)) = &*ocr_report {
                    <OcrReportPanel report={report.clone()} preview={preview.clone()} duration_ms={*duration_ms} />
                }
                if !downloads.is_empty() {
                    <div class="results" aria-live="polite">
                        <div class="results-header">
                            <div>
                                <p class="step">{"02 / Rezultat"}</p>
                                <h2>{"Fișiere pregătite"}</h2>
                            </div>
                            if let Some(summary) = &*process_summary {
                                <div class="perf-metrics">
                                    <span>{format!("Procesat local în {} ms", summary.duration_ms)}</span>
                                    if let Some(savings) = savings_summary(summary.input_bytes, summary.output_bytes) {
                                        <span>{savings}</span>
                                    }
                                </div>
                            }
                        </div>
                        if downloads.len() >= 2 {
                            <div class="zip-bar">
                                <span>{format!("{} fișiere generate — împachetează-le local într-o singură arhivă ZIP", downloads.len())}</span>
                                if let Some(archive) = &*zip_download {
                                    <a class="inline-action" href={archive.url.clone()} download={archive.name.clone()}>
                                        {format!("Descarcă {} ({}) ↓", archive.name, format_bytes(archive.size_bytes))}
                                    </a>
                                } else {
                                    <button type="button" class="inline-action" disabled={*zipping} onclick={on_bundle_zip}>
                                        {if *zipping { "Arhivez ZIP…" } else { "Creează arhivă .zip" }}
                                    </button>
                                }
                            </div>
                        }
                        <div class="download-list">
                            {downloads.iter().map(|file| html! {
                                <div>
                                    <a class="download-link" href={file.url.clone()} download={file.name.clone()}>
                                        <span>{&file.name}</span>
                                        <span class="download-right">
                                            <small>{format_bytes(file.size_bytes)}</small>
                                            <span aria-hidden="true">{"↓"}</span>
                                        </span>
                                    </a>
                                    if is_compare && file.name.starts_with("diff-page-") {
                                        <img class="output-preview-img" src={file.url.clone()} alt={file.name.clone()} loading="lazy" />
                                    }
                                    if let Some(pdf_file) = file.chain_pdf.clone() {
                                        <div class="chain-bar">
                                            <button
                                                type="button"
                                                class="inline-action"
                                                onclick={{
                                                    let open_output_preview = open_output_preview.clone();
                                                    let preview_file = pdf_file.clone();
                                                    let preview_name = file.name.clone();
                                                    Callback::from(move |_| {
                                                        open_output_preview
                                                            .emit((preview_file.clone(), preview_name.clone()));
                                                    })
                                                }}
                                            >
                                                {"Previzualizează PDF"}
                                            </button>
                                            <span class="chain-label">{"Continuă direct în:"}</span>
                                            {CHAIN_TARGETS.iter().filter(|(op, _)| *op != *operation).map(|&(target_op, label)| {
                                                let chain_pdf_to = chain_pdf_to.clone();
                                                let pdf_file = pdf_file.clone();
                                                html! {
                                                    <button
                                                        type="button"
                                                        class="inline-action"
                                                        onclick={Callback::from(move |_| chain_pdf_to.emit((target_op, pdf_file.clone())))}
                                                    >
                                                        {label}
                                                    </button>
                                                }
                                            }).collect::<Html>()}
                                        </div>
                                    }
                                </div>
                            }).collect::<Html>()}
                        </div>
                        if let Some((_file, name, page, total)) = &*output_preview {
                            <OutputPdfPreviewer
                                file_name={name.clone()}
                                page_number={*page}
                                page_count={*total}
                                image_url={(*output_preview_url).clone()}
                                loading={*output_preview_loading}
                                on_prev={{
                                    let output_preview = output_preview.clone();
                                    Callback::from(move |()| {
                                        if let Some((f, n, p, t)) = (*output_preview).clone()
                                            && p > 1
                                        {
                                            output_preview.set(Some((f, n, p - 1, t)));
                                        }
                                    })
                                }}
                                on_next={{
                                    let output_preview = output_preview.clone();
                                    Callback::from(move |()| {
                                        if let Some((f, n, p, t)) = (*output_preview).clone()
                                            && p < t
                                        {
                                            output_preview.set(Some((f, n, p + 1, t)));
                                        }
                                    })
                                }}
                                on_close={{
                                    let output_preview = output_preview.clone();
                                    Callback::from(move |()| output_preview.set(None))
                                }}
                            />
                        }
                    </div>
                }
            </section>

            if let Some(session) = &*auth_session && session.user.email_verified {
                <storage::PrivateHistory key={format!("storage-{}", session.user.id)} session={session.clone()} results={downloads.iter().filter_map(|file| file.chain_pdf.clone()).collect::<Vec<_>>()} on_changed={{let revision = history_revision.clone(); Callback::from(move |()| revision.set(revision.wrapping_add(1)))}} />
                <rag::RagPanel key={format!("rag-{}", session.user.id)} session={session.clone()} history_revision={*history_revision} />
                <webhooks::WebhookPanel key={format!("webhook-{}", session.user.id)} session={session.clone()} />
                <ai::AiPanel key={format!("ai-{}", session.user.id)} session={session.clone()} text_results={downloads.iter().filter_map(|file| file.raw_file.clone()).filter(|file| file.type_().starts_with("text/plain")).collect::<Vec<_>>()} />
            }

            <section class="seo-section" aria-labelledby="about-heading">
                <div class="section-heading compact-heading">
                    <div>
                        <p class="step">{"ARHITECTURĂ LOCAL-FIRST"}</p>
                        <h2 id="about-heading">{"De ce rulează rapid și privat"}</h2>
                    </div>
                </div>
                <div class="feature-grid">
                    <article class="feature-card">
                        <h3>{"Motor Rust compilat în WebAssembly"}</h3>
                        <p>{"Operațiile rulează într-un Web Worker dedicat, reutilizat între cereri, cu transfer zero-copy al ArrayBuffer-ului între interfață și motorul PDF."}</p>
                    </article>
                    <article class="feature-card">
                        <h3>{"Procesare locală a documentelor"}</h3>
                        <p>{"Conținutul PDF este procesat în browser. Salvarea explicită în istoricul privat opțional transferă PDF-ul rezultat către providerul afișat. Indexul privat opțional stochează textul extras numai după confirmare. Asistentul AI opțional trimite întrebarea și textul sau fragmentele alese, după confirmarea fiecărei cereri. Parolele și cheile de semnare rămân locale. 27 de operații reale: Merge, Split, Compress, Delete, Imagini ↔ PDF, Page Numbers, Metadata, Rotate, Reorder, Crop, Watermark Unicode, Adnotare vectorială, Completare formulare AcroForm, Conversie/Validare PDF/A-2b, Comparare vizuală, N-Up, Semne de carte, OCR română/engleză, Extract Text/Images, Redact, AES-256 Encrypt/Decrypt, Semnare PKCS#7, Verificare X.509 și Flatten."}</p>
                    </article>
                    <article class="feature-card">
                        <h3>{"Randare locală & previzualizare rezultat"}</h3>
                        <p>{"Paginile sunt randate real în Rust (hayro) ca thumbnail-uri, fundal interactiv pentru Crop/Redact/Watermark/Sign/Adnotează și previzualizare live pagină cu pagină înainte de descărcare, cu export ZIP și continuare între unelte în memorie."}</p>
                    </article>
                </div>
                <div class="faq-list">
                    <details class="faq-item">
                        <summary>{"Fișierele mele PDF sunt încărcate pe un server?"}</summary>
                        <p>{"Toate transformările PDF, randarea paginilor, adnotările, completarea formularelor, conversia PDF/A-2b, criptarea AES-256 și semnarea PKCS#7 se execută exclusiv pe dispozitivul tău, în memoria browserului, într-un Web Worker WebAssembly. Salvarea explicită în istoricul privat transferă fișierul, iar asistentul AI opțional transferă numai textul și cererea confirmate."}</p>
                    </details>
                    <details class="faq-item">
                        <summary>{"Ce operații PDF sunt suportate momentan?"}</summary>
                        <p>{"27 de operații: Merge, Split, Compress, Delete Pages, Imagini JPG/PNG → PDF, PDF → Imagini PNG, Page Numbers Unicode, Metadata Editor, Rotate, Reorder, Crop, Watermark Unicode, Adnotează (text/highlight/dreptunghi/desen), Completează formulare AcroForm, PDF/A-2b (ISO 19005-2 + validare), Comparare vizuală, N-Up vectorial, Semne de carte, OCR română/engleză, Extract Text UTF-8, Extrage imagini, Redact permanent, Protejează AES-256, Deblochează, Semnează PKCS#7, Verifică semnături X.509 și Flatten — plus arhivare ZIP și previzualizare rezultat."}</p>
                    </details>
                    <details class="faq-item">
                        <summary>{"Funcționează și cu PDF-uri protejate prin parolă?"}</summary>
                        <p>{"Da. Documentele criptate sunt detectate automat de inspector și pot fi deblocate local în instrumentul Deblochează PDF (RC4, AES-128, AES-256), iar apoi procesate sau criptate din nou cu AES-256."}</p>
                    </details>
                </div>
            </section>

            <footer>
                <span>{"Local PDF processing · Optional private history and AI"}</span>
                <span>{"Engine v0.1 · Protocol v1 · Zero-Copy Worker"}</span>
            </footer>
        </main>
    }
}

impl worker::WorkerFile {
    fn into_download(self) -> Result<DownloadFile, String> {
        let parts = js_sys::Array::of1(self.bytes.as_ref());
        let options = BlobPropertyBag::new();
        options.set_type(&self.mime_type);
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)
            .map_err(|error| format!("Nu am putut crea rezultatul: {error:?}"))?;
        let url = Url::create_object_url_with_blob(&blob)
            .map_err(|error| format!("Nu am putut crea linkul: {error:?}"))?;
        let file_options = FilePropertyBag::new();
        file_options.set_type(&self.mime_type);
        let raw_file =
            File::new_with_u8_array_sequence_and_options(&parts, &self.name, &file_options).ok();
        let chain_pdf = (self.mime_type == "application/pdf")
            .then(|| raw_file.clone())
            .flatten();
        Ok(DownloadFile {
            name: self.name,
            url,
            size_bytes: u64::from(self.size_bytes),
            chain_pdf,
            raw_file,
        })
    }
}

fn parse_bookmarks(text: &str) -> Result<Vec<BookmarkEntry>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            let invalid = || {
                format!(
                    "Linia {}: folosește formatul nivel | pagină | titlu.",
                    index + 1
                )
            };
            let mut fields = line.splitn(3, '|').map(str::trim);
            let depth = fields
                .next()
                .and_then(|value| value.parse::<u8>().ok())
                .ok_or_else(invalid)?;
            let page = fields
                .next()
                .and_then(|value| value.parse::<u32>().ok())
                .ok_or_else(invalid)?;
            let title = fields
                .next()
                .filter(|title| !title.is_empty())
                .ok_or_else(invalid)?;
            Ok(BookmarkEntry {
                title: title.to_owned(),
                page,
                depth,
            })
        })
        .collect()
}

fn is_pdf_file(file: &File) -> bool {
    let mime = file.type_();
    let name = file.name();
    mime == "application/pdf"
        || std::path::Path::new(&name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn is_image_file(file: &File) -> bool {
    let mime = file.type_();
    let name = file.name();
    matches!(mime.as_str(), "image/jpeg" | "image/png")
        || std::path::Path::new(&name).extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("png")
        })
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn file_size_u64(file: &File) -> u64 {
    file.size().max(0.0).round() as u64
}

fn total_file_bytes(files: &[File]) -> u64 {
    files
        .iter()
        .map(file_size_u64)
        .fold(0_u64, u64::saturating_add)
}

fn sequential_order(page_count: u32) -> String {
    (1..=page_count)
        .map(|page| page.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn reversed_order(page_count: u32) -> String {
    (1..=page_count)
        .rev()
        .map(|page| page.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[allow(clippy::cast_precision_loss)]
fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        format!("{:.2} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

#[allow(clippy::cast_precision_loss)]
fn savings_summary(input_bytes: u64, output_bytes: u64) -> Option<String> {
    if input_bytes == 0 || output_bytes == 0 {
        return None;
    }
    if output_bytes < input_bytes {
        let saved = (input_bytes - output_bytes) as f64 / input_bytes as f64 * 100.0;
        Some(format!(
            "{} → {} (−{saved:.1}%)",
            format_bytes(input_bytes),
            format_bytes(output_bytes)
        ))
    } else {
        Some(format!(
            "{} → {}",
            format_bytes(input_bytes),
            format_bytes(output_bytes)
        ))
    }
}

fn parse_ranges(value: &str) -> Result<Vec<PageRange>, String> {
    let mut ranges = Vec::new();
    for item in value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let parts = item.split('-').map(str::trim).collect::<Vec<_>>();
        let range = match parts.as_slice() {
            [page] => {
                let page = page
                    .parse::<u32>()
                    .map_err(|_| format!("Pagina „{page}” nu este validă."))?;
                PageRange {
                    start: page,
                    end: page,
                }
            }
            [start, end] => PageRange {
                start: start
                    .parse::<u32>()
                    .map_err(|_| format!("Pagina „{start}” nu este validă."))?,
                end: end
                    .parse::<u32>()
                    .map_err(|_| format!("Pagina „{end}” nu este validă."))?,
            },
            _ => return Err(format!("Intervalul „{item}” nu este valid.")),
        };
        if range.start == 0 || range.start > range.end {
            return Err(format!("Intervalul „{item}” nu este valid."));
        }
        ranges.push(range);
    }
    if ranges.is_empty() {
        return Err("Introdu cel puțin un interval de pagini.".to_owned());
    }
    Ok(ranges)
}

fn parse_order(value: &str) -> Result<Vec<u32>, String> {
    let pages = value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| {
            item.parse::<u32>()
                .map_err(|_| format!("Pagina „{item}” nu este validă."))
        })
        .collect::<Result<Vec<_>, _>>()?;

    if pages.is_empty() {
        return Err("Introdu ordinea completă a paginilor.".to_owned());
    }
    if pages.contains(&0) {
        return Err("Paginile sunt numerotate începând de la 1.".to_owned());
    }
    Ok(pages)
}

fn parse_rectangle(value: &str) -> Result<PdfRect, String> {
    let coordinates = value
        .split(',')
        .map(str::trim)
        .map(|item| {
            item.parse::<f32>()
                .map_err(|_| format!("Coordonata „{item}” nu este validă."))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let [left, bottom, right, top] = coordinates.as_slice() else {
        return Err("Introdu exact patru coordonate: left, bottom, right, top.".to_owned());
    };
    if !coordinates.iter().all(|coordinate| coordinate.is_finite()) {
        return Err("Coordonatele trebuie să fie numere finite.".to_owned());
    }
    if left >= right || bottom >= top {
        return Err("CropBox trebuie să aibă lățime și înălțime pozitive.".to_owned());
    }
    Ok(PdfRect {
        left: *left,
        bottom: *bottom,
        right: *right,
        top: *top,
    })
}

fn parse_watermark(text: &str, value: &str) -> Result<WatermarkOptions, String> {
    let chars = text.chars().count();
    if chars == 0 || chars > MAX_WATERMARK_CHARS {
        return Err("Textul watermark trebuie să aibă între 1 și 256 caractere.".to_owned());
    }
    if text.chars().any(char::is_control) {
        return Err("Textul watermark nu poate conține caractere de control.".to_owned());
    }
    let values = value
        .split(',')
        .map(str::trim)
        .map(|item| {
            item.parse::<f32>()
                .map_err(|_| format!("Valoarea „{item}” nu este validă."))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let [x, y, font_size, rotation_degrees, opacity] = values.as_slice() else {
        return Err("Introdu exact: x, y, mărime, rotație, opacitate.".to_owned());
    };
    if !values.iter().all(|number| number.is_finite()) {
        return Err("Opțiunile watermark trebuie să fie numere finite.".to_owned());
    }
    if !(1.0..=500.0).contains(font_size) {
        return Err("Mărimea fontului trebuie să fie între 1 și 500.".to_owned());
    }
    if !(0.0 < *opacity && *opacity <= 1.0) {
        return Err("Opacitatea trebuie să fie mai mare decât 0 și cel mult 1.".to_owned());
    }
    Ok(WatermarkOptions {
        text: text.to_owned(),
        x: *x,
        y: *y,
        font_size: *font_size,
        rotation_degrees: *rotation_degrees,
        opacity: *opacity,
    })
}

fn parse_images_options(
    page_size: ImagePageSize,
    margin_text: &str,
) -> Result<ImagesToPdfOptions, String> {
    let margin_pt = if page_size == ImagePageSize::Original {
        0.0
    } else {
        let value = margin_text
            .trim()
            .parse::<f32>()
            .map_err(|_| "Marginea trebuie să fie un număr valid (0–200 pt).".to_owned())?;
        if !value.is_finite() || !(0.0..=200.0).contains(&value) {
            return Err("Marginea trebuie să fie între 0 și 200 pt.".to_owned());
        }
        value
    };
    Ok(ImagesToPdfOptions {
        page_size,
        margin_pt,
    })
}

fn parse_page_numbers(
    template: &str,
    position: PageNumberPosition,
    start_text: &str,
    style_text: &str,
) -> Result<PageNumberOptions, String> {
    let chars = template.chars().count();
    if chars == 0 || chars > 128 {
        return Err("Șablonul de numerotare trebuie să aibă între 1 și 128 caractere.".to_owned());
    }
    if template.chars().any(char::is_control) {
        return Err("Șablonul de numerotare nu poate conține caractere de control.".to_owned());
    }
    let start_number = start_text
        .trim()
        .parse::<u32>()
        .map_err(|_| "Numărul de start trebuie să fie un întreg pozitiv.".to_owned())?;
    let values = style_text
        .split(',')
        .map(str::trim)
        .map(|item| {
            item.parse::<f32>()
                .map_err(|_| format!("Valoarea „{item}” nu este validă."))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let [font_size, margin_pt, opacity] = values.as_slice() else {
        return Err("Introdu exact: mărime, margine, opacitate.".to_owned());
    };
    if !values.iter().all(|number| number.is_finite()) {
        return Err("Opțiunile de numerotare trebuie să fie numere finite.".to_owned());
    }
    if !(4.0..=144.0).contains(font_size) {
        return Err("Mărimea fontului trebuie să fie între 4 și 144 pt.".to_owned());
    }
    if !(0.0..=300.0).contains(margin_pt) {
        return Err("Marginea trebuie să fie între 0 și 300 pt.".to_owned());
    }
    if !(0.0 < *opacity && *opacity <= 1.0) {
        return Err("Opacitatea trebuie să fie între 0 și 1.".to_owned());
    }
    Ok(PageNumberOptions {
        template: template.to_owned(),
        position,
        start_number,
        font_size: *font_size,
        margin_pt: *margin_pt,
        opacity: *opacity,
    })
}

fn revoke_downloads(downloads: &UseStateHandle<Vec<DownloadFile>>) {
    for file in downloads.iter() {
        let _ = Url::revoke_object_url(&file.url);
    }
}

fn revoke_map_urls(urls: &UseStateHandle<BTreeMap<u32, String>>) {
    for url in urls.values() {
        let _ = Url::revoke_object_url(url);
    }
}

fn revoke_opt_url(url: &UseStateHandle<Option<String>>) {
    if let Some(existing) = url.as_ref() {
        let _ = Url::revoke_object_url(existing);
    }
}

fn revoke_opt_download(download: &UseStateHandle<Option<DownloadFile>>) {
    if let Some(existing) = download.as_ref() {
        let _ = Url::revoke_object_url(&existing.url);
    }
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn bytes_to_blob_url(bytes: &js_sys::Uint8Array, mime_type: &str) -> Result<String, String> {
    let parts = js_sys::Array::of1(bytes.as_ref());
    let options = BlobPropertyBag::new();
    options.set_type(mime_type);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)
        .map_err(|error| format!("Nu am putut crea blob-ul de previzualizare: {error:?}"))?;
    Url::create_object_url_with_blob(&blob)
        .map_err(|error| format!("Nu am putut crea URL-ul de previzualizare: {error:?}"))
}

#[derive(Serialize)]
struct TelemetryReport<'a> {
    operation: &'a str,
    status: &'a str,
    duration_ms: f64,
}

fn report_telemetry(operation: Operation, status: &'static str, duration_ms: u64) {
    if matches!(
        operation,
        Operation::Inspect | Operation::InspectForms | Operation::Unknown
    ) {
        return;
    }
    spawn_local(async move {
        let duration_ms =
            u32::try_from(duration_ms.min(86_400_000)).map_or(86_400_000.0, f64::from);
        let report = TelemetryReport {
            operation: operation.as_label(),
            status,
            duration_ms,
        };
        let Ok(request) = Request::post("/api/v1/telemetry/pdf-operations").json(&report) else {
            return;
        };
        let _ = request.send().await;
    });
}

fn main() {
    yew::Renderer::<App>::new().render();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bookmark_titles_and_levels() {
        assert_eq!(
            parse_bookmarks("0 | 1 | Introducere\n\n1 | 2 | Titlu | Detalii").unwrap(),
            vec![
                BookmarkEntry {
                    depth: 0,
                    page: 1,
                    title: "Introducere".to_owned()
                },
                BookmarkEntry {
                    depth: 1,
                    page: 2,
                    title: "Titlu | Detalii".to_owned()
                },
            ]
        );
        assert!(parse_bookmarks("0 | x | Invalid").is_err());
        assert!(parse_bookmarks("0 | 1 | ").is_err());
        assert!(parse_bookmarks("").unwrap().is_empty());
    }

    #[test]
    fn parses_valid_and_rejects_invalid_ranges() {
        assert_eq!(
            parse_ranges("1-3, 5, 8-10"),
            Ok(vec![
                PageRange { start: 1, end: 3 },
                PageRange { start: 5, end: 5 },
                PageRange { start: 8, end: 10 },
            ])
        );
        assert!(parse_ranges("").is_err());
        assert!(parse_ranges("0-2").is_err());
        assert!(parse_ranges("4-2").is_err());
        assert!(parse_ranges("1-2-3").is_err());
    }

    #[test]
    fn parses_order_and_generates_sequences() {
        assert_eq!(parse_order("4, 2, 1, 3"), Ok(vec![4, 2, 1, 3]));
        assert!(parse_order("0, 1").is_err());
        assert!(parse_order("").is_err());
        assert_eq!(sequential_order(4), "1, 2, 3, 4");
        assert_eq!(reversed_order(4), "4, 3, 2, 1");
    }

    #[test]
    fn parses_rectangles_watermarks_images_and_page_numbers() {
        let rect = parse_rectangle("10, 20, 400, 600").expect("valid rectangle");
        assert!((rect.left - 10.0).abs() < 0.01);
        assert!((rect.top - 600.0).abs() < 0.01);
        assert!(parse_rectangle("400, 20, 10, 600").is_err());
        assert!(parse_rectangle("10, 20, 30").is_err());

        let wm = parse_watermark("CONFIDENȚIAL · ȘEF", "72, 400, 48, 30, 0.25")
            .expect("Unicode watermark should parse");
        assert_eq!(wm.text, "CONFIDENȚIAL · ȘEF");
        assert!(parse_watermark("bad\nline", "72, 400, 48, 30, 0.25").is_err());
        assert!(parse_watermark("DRAFT", "72, 400, 48, 30, 0.0").is_err());
        assert!(parse_watermark("DRAFT", "72, 400, 600, 30, 0.5").is_err());

        let img = parse_images_options(ImagePageSize::FitA4, "24").expect("valid image options");
        assert!((img.margin_pt - 24.0).abs() < 0.01);
        assert!(parse_images_options(ImagePageSize::FitA4, "250").is_err());

        let pn = parse_page_numbers(
            "Pagină {page} / {total}",
            PageNumberPosition::BottomRight,
            "1",
            "11, 28, 0.85",
        )
        .expect("valid page numbers");
        assert_eq!(pn.position, PageNumberPosition::BottomRight);
        assert!(
            parse_page_numbers("", PageNumberPosition::BottomCenter, "1", "11, 28, 0.85").is_err()
        );
    }

    #[test]
    fn formats_byte_sizes_and_compression_savings() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.00 MiB");
        assert_eq!(
            savings_summary(1000, 400).as_deref(),
            Some("1000 B → 400 B (−60.0%)")
        );
        assert_eq!(savings_summary(0, 100), None);
    }
}
