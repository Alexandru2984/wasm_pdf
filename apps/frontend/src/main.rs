mod auth;
mod seo;
mod worker;

use auth::{AuthPanel, AuthSession};
use gloo::events::EventListener;
use gloo::net::http::Request;
use seo::{
    TOOLS, initial_operation_from_location, operation_from_path, seo_for, sync_head_and_url,
};
use serde::Serialize;
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    BlobPropertyBag, DragEvent, Event, File, HtmlInputElement, HtmlSelectElement, InputEvent,
    MouseEvent, Url,
};
use worker::{
    CompressOptions, DocumentInfo, Operation, OperationOptions, PageRange, PdfRect,
    WatermarkOptions, WorkerResponse,
};
use yew::prelude::*;

#[derive(Clone, PartialEq)]
struct DownloadFile {
    name: String,
    url: String,
    size_bytes: u64,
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
    let range_text = use_state(|| "1-1".to_owned());
    let angle_degrees = use_state(|| 90_i16);
    let order_text = use_state(String::new);
    let crop_text = use_state(|| "0, 0, 595, 842".to_owned());
    let watermark_text = use_state(|| "CONFIDENTIAL".to_owned());
    let watermark_geometry = use_state(|| "72, 400, 48, 30, 0.25".to_owned());
    let strip_metadata = use_state(|| false);
    let busy = use_state(|| false);
    let error = use_state(|| None::<String>);
    let downloads = use_state(Vec::<DownloadFile>::new);
    let process_summary = use_state(|| None::<ProcessSummary>);
    let auth_session = use_state(|| None::<AuthSession>);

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

    // Automatically inspect the primary PDF locally whenever a single file is loaded.
    {
        let primary_file = files.first().cloned();
        let file_count = files.len();
        let current_op = *operation;
        let doc_info = doc_info.clone();
        let inspecting = inspecting.clone();
        let range_text = range_text.clone();
        let order_text = order_text.clone();
        let crop_text = crop_text.clone();
        let file_signature = primary_file
            .as_ref()
            .map(|file| (file.name(), file.size().to_bits(), file_count));
        use_effect_with(file_signature, move |_| {
            if let Some(file) = primary_file
                && file_count == 1
            {
                inspecting.set(true);
                let doc_info = doc_info.clone();
                let inspecting = inspecting.clone();
                let range_text = range_text.clone();
                let order_text = order_text.clone();
                let crop_text = crop_text.clone();
                spawn_local(async move {
                    let Ok(request) = worker::read_inspect_request(file).await else {
                        inspecting.set(false);
                        return;
                    };
                    let callback_inspecting = inspecting.clone();
                    let callback =
                        Callback::from(move |response: Result<WorkerResponse, String>| {
                            callback_inspecting.set(false);
                            if let Ok(WorkerResponse::Inspected { info, .. }) = response {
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

    let select_operation = {
        let operation = operation.clone();
        let files = files.clone();
        let doc_info = doc_info.clone();
        let downloads = downloads.clone();
        let process_summary = process_summary.clone();
        let range_text = range_text.clone();
        let order_text = order_text.clone();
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
            files.set(Vec::new());
            doc_info.set(None);
            error.set(None);
            process_summary.set(None);
            revoke_downloads(&downloads);
            downloads.set(Vec::new());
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
        Callback::from(move |incoming: Vec<File>| {
            let pdfs = incoming.into_iter().filter(is_pdf_file).collect::<Vec<_>>();
            if pdfs.is_empty() {
                error.set(Some(
                    "Selectează sau trage fișiere PDF valide (.pdf).".to_owned(),
                ));
                return;
            }
            if *operation == Operation::Merge {
                let mut combined = (*files).clone();
                combined.extend(pdfs);
                files.set(combined);
            } else {
                files.set(pdfs.into_iter().take(1).collect());
            }
            error.set(None);
            process_summary.set(None);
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
                error.set(Some("Selectează cel puțin un fișier PDF.".to_owned()));
                return;
            }
            if current_operation != Operation::Merge && selected_files.len() != 1 {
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
            let compress = CompressOptions {
                strip_metadata: *strip_metadata,
            };
            let input_bytes = total_file_bytes(&selected_files);

            busy.set(true);
            error.set(None);
            process_summary.set(None);
            revoke_downloads(&downloads);
            downloads.set(Vec::new());

            let busy = busy.clone();
            let error = error.clone();
            let downloads = downloads.clone();
            let process_summary = process_summary.clone();
            spawn_local(async move {
                let request = match worker::read_request(
                    current_operation,
                    selected_files,
                    OperationOptions {
                        ranges,
                        angle_degrees: current_angle,
                        order,
                        rectangle,
                        watermark,
                        compress,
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
                        Ok(WorkerResponse::Inspected { .. }) => {}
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

    let current_tool = seo_for(*operation);
    let is_merge = *operation == Operation::Merge;
    let is_split = *operation == Operation::Split;
    let is_rotate = *operation == Operation::Rotate;
    let is_reorder = *operation == Operation::Reorder;
    let is_crop = *operation == Operation::Crop;
    let is_watermark = *operation == Operation::Watermark;
    let is_extract_text = *operation == Operation::ExtractText;
    let is_flatten = *operation == Operation::Flatten;
    let is_compress = *operation == Operation::Compress;
    let is_delete_pages = *operation == Operation::DeletePages;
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
                        <strong>{if is_merge { "Trage PDF-urile aici sau click pentru selectare" } else { "Trage un PDF aici sau click pentru selectare" }}</strong>
                        <span>{"Drag & drop suportat · max. 256 MiB per operație"}</span>
                    </label>
                    <input
                        id="pdf-files"
                        class="file-input"
                        type="file"
                        accept="application/pdf,.pdf"
                        multiple={is_merge}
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
                                            <strong>{file.name()}</strong>
                                            <small>{format_bytes(file_size_u64(file))}</small>
                                        </span>
                                        <span class="queue-controls">
                                            if is_merge && count > 1 {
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
                }

                if is_split || is_delete_pages || is_rotate || is_crop || is_watermark || is_extract_text {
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
                            } else if is_delete_pages {
                                "Pagini de șters"
                            } else {
                                "Intervale de pagini"
                            }}
                        </label>
                        <input
                            id="ranges"
                            type="text"
                            value={(*range_text).clone()}
                            oninput={on_range_change}
                            placeholder={if is_rotate || is_crop || is_watermark || is_extract_text {
                                "Gol = toate paginile; ex. 1-3, 5"
                            } else {
                                "1-3, 5, 8-10"
                            }}
                            disabled={*busy}
                        />
                        <small>
                            {if is_delete_pages {
                                "Intervalele selectate vor fi eliminate. Cel puțin o pagină trebuie să rămână."
                            } else if is_rotate || is_crop || is_watermark || is_extract_text {
                                "Lasă gol pentru toate paginile. Intervalele sunt inclusive."
                            } else {
                                "Intervalele sunt inclusive și numerotate de la 1."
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
                            if let Some(info) = &*doc_info
                                && let Some(page) = info.pages.first()
                            {
                                <button
                                    type="button"
                                    class="inline-action"
                                    disabled={*busy}
                                    onclick={{
                                        let crop_text = crop_text.clone();
                                        let media = page.media_box;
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
                                    {"Taie 36 pt de pe margini"}
                                </button>
                            }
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
                    </div>
                }

                if is_watermark {
                    <div class="range-field">
                        <label class="field-label" for="watermark-text">{"Text watermark"}</label>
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
                        <small>{"Text ASCII imprimabil; opacitatea este în intervalul (0, 1]."}</small>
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

                if is_flatten {
                    <div class="notice">
                        {"Câmpurile de formular AcroForm (inclusiv appearance matrices complexe) sunt transformate în conținut permanent. Linkurile și comentariile rămân adnotări."}
                    </div>
                }

                <button class="process-button" onclick={on_process} disabled={*busy || files.is_empty()}>
                    if *busy {
                        <span class="spinner" aria-hidden="true"></span>
                        {"Procesez în worker…"}
                    } else {
                        {current_tool.action_label}
                    }
                </button>

                if let Some(message) = &*error {
                    <div class="notice error" role="alert">{message}</div>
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
                        <div class="download-list">
                            {downloads.iter().map(|file| html! {
                                <a class="download-link" href={file.url.clone()} download={file.name.clone()}>
                                    <span>{&file.name}</span>
                                    <span class="download-right">
                                        <small>{format_bytes(file.size_bytes)}</small>
                                        <span aria-hidden="true">{"↓"}</span>
                                    </span>
                                </a>
                            }).collect::<Html>()}
                        </div>
                    </div>
                }
            </section>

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
                        <h3>{"Zero upload de documente"}</h3>
                        <p>{"Conținutul PDF nu părăsește browserul. Poți uni, separa, comprima, șterge pagini, roti, reordona, decupa, aplica watermark, extrage text și fixa formulare AcroForm complet local."}</p>
                    </article>
                    <article class="feature-card">
                        <h3>{"Fără blocarea interfeței"}</h3>
                        <p>{"Worker-ul izolat procesează documente de până la 256 MiB fără să înghețe tab-ul, iar inspectorul afișează instant numărul de pagini și dimensiunile."}</p>
                    </article>
                </div>
                <div class="faq-list">
                    <details class="faq-item">
                        <summary>{"Fișierele mele PDF sunt încărcate pe un server?"}</summary>
                        <p>{"Nu. Toate transformările PDF se execută exclusiv pe dispozitivul tău, în memoria browserului, într-un Web Worker WebAssembly. Serverul nu primește bytes sau text din documente."}</p>
                    </details>
                    <details class="faq-item">
                        <summary>{"Ce operații PDF sunt suportate momentan?"}</summary>
                        <p>{"Merge, Split, Compress (cu curățare opțională de metadate), Delete Pages, Rotate, Reorder, Crop, Watermark text ASCII, Extract Text UTF-8 și Flatten pentru formulare AcroForm."}</p>
                    </details>
                    <details class="faq-item">
                        <summary>{"Funcționează și cu PDF-uri protejate prin parolă?"}</summary>
                        <p>{"Documentele criptate sunt detectate automat și trebuie decriptate înainte de procesare pentru a evita modificări parțiale sau coruperea structurii."}</p>
                    </details>
                </div>
            </section>

            <footer>
                <span>{"PDF contents never cross the network boundary."}</span>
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
        Ok(DownloadFile {
            name: self.name,
            url,
            size_bytes: u64::from(self.size_bytes),
        })
    }
}

fn is_pdf_file(file: &File) -> bool {
    let mime = file.type_();
    let name = file.name();
    mime == "application/pdf"
        || std::path::Path::new(&name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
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
    if text.is_empty() || text.len() > 256 {
        return Err("Textul watermark trebuie să aibă între 1 și 256 bytes.".to_owned());
    }
    if !text
        .bytes()
        .all(|byte| byte == b' ' || byte.is_ascii_graphic())
    {
        return Err(
            "Watermark-ul standard acceptă momentan caractere ASCII imprimabile.".to_owned(),
        );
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

fn revoke_downloads(downloads: &UseStateHandle<Vec<DownloadFile>>) {
    for file in downloads.iter() {
        let _ = Url::revoke_object_url(&file.url);
    }
}

#[derive(Serialize)]
struct TelemetryReport<'a> {
    operation: &'a str,
    status: &'a str,
    duration_ms: f64,
}

fn report_telemetry(operation: Operation, status: &'static str, duration_ms: u64) {
    if matches!(operation, Operation::Inspect | Operation::Unknown) {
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
    fn parses_rectangles_and_watermarks() {
        let rect = parse_rectangle("10, 20, 400, 600").expect("valid rectangle");
        assert!((rect.left - 10.0).abs() < 0.01);
        assert!((rect.top - 600.0).abs() < 0.01);
        assert!(parse_rectangle("400, 20, 10, 600").is_err());
        assert!(parse_rectangle("10, 20, 30").is_err());

        let wm = parse_watermark("DRAFT", "72, 400, 48, 30, 0.25").expect("valid watermark");
        assert_eq!(wm.text, "DRAFT");
        assert!(parse_watermark("confidențial", "72, 400, 48, 30, 0.25").is_err());
        assert!(parse_watermark("DRAFT", "72, 400, 48, 30, 0.0").is_err());
        assert!(parse_watermark("DRAFT", "72, 400, 600, 30, 0.5").is_err());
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
