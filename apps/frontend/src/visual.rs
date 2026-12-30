//! CSP-safe SVG visual components (no inline `style=` attributes) for
//! interactive page selection, visual page reordering, drag-to-draw `CropBox`
//! and `Redact` overlays, and drag-to-place watermark geometry previews.

use std::collections::{BTreeMap, BTreeSet};

use wasm_bindgen::JsCast;
use web_sys::{Element, PointerEvent};
use yew::prelude::*;

use crate::worker::{
    AnnotationItem, PageInfo, PageRange, PdfRect, RedactionRegion, WatermarkOptions,
};

const MAX_RENDERED_CARDS: usize = 120;

/// Format a sorted set of 1-based page numbers into compact inclusive ranges,
/// e.g. `[1, 2, 3, 5, 7, 8]` -> `"1-3, 5, 7-8"`.
pub fn pages_to_range_string(pages: &BTreeSet<u32>) -> String {
    let mut parts = Vec::new();
    let mut iter = pages.iter().copied();
    let Some(mut start) = iter.next() else {
        return String::new();
    };
    let mut end = start;
    for page in iter {
        if page == end.saturating_add(1) {
            end = page;
        } else {
            parts.push(format_range(start, end));
            start = page;
            end = page;
        }
    }
    parts.push(format_range(start, end));
    parts.join(", ")
}

fn format_range(start: u32, end: u32) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

/// Expand parsed ranges into a bounded set of 1-based page numbers.
pub fn expand_ranges(ranges: &[PageRange], page_count: u32) -> BTreeSet<u32> {
    let mut pages = BTreeSet::new();
    for range in ranges {
        let lo = range.start.max(1);
        let hi = range.end.min(page_count);
        if lo <= hi {
            pages.extend(lo..=hi);
        }
    }
    pages
}

#[derive(Properties, PartialEq)]
pub struct PageSelectorGridProps {
    pub pages: Vec<PageInfo>,
    pub selected: BTreeSet<u32>,
    pub thumbnails: BTreeMap<u32, String>,
    pub disabled: bool,
    pub on_change: Callback<BTreeSet<u32>>,
}

#[function_component(PageSelectorGrid)]
pub fn page_selector_grid(props: &PageSelectorGridProps) -> Html {
    let total = props.pages.len();
    if total == 0 {
        return Html::default();
    }
    let truncated = total > MAX_RENDERED_CARDS;
    let visible = &props.pages[..total.min(MAX_RENDERED_CARDS)];
    let page_count = u32::try_from(total).unwrap_or(u32::MAX);

    let select_all = {
        let on_change = props.on_change.clone();
        Callback::from(move |_| on_change.emit((1..=page_count).collect()))
    };
    let select_odd = {
        let on_change = props.on_change.clone();
        Callback::from(move |_| on_change.emit((1..=page_count).filter(|p| p % 2 == 1).collect()))
    };
    let select_even = {
        let on_change = props.on_change.clone();
        Callback::from(move |_| on_change.emit((1..=page_count).filter(|p| p % 2 == 0).collect()))
    };
    let select_none = {
        let on_change = props.on_change.clone();
        Callback::from(move |_| on_change.emit(BTreeSet::new()))
    };

    html! {
        <div class="visual-panel" aria-label="Selector vizual de pagini">
            <div class="field-row">
                <span class="field-label">{format!("Pagini vizuale ({} selectate / {total})", props.selected.len())}</span>
                <div class="preset-row">
                    <button type="button" class="inline-action" disabled={props.disabled} onclick={select_all}>{"Toate"}</button>
                    <button type="button" class="inline-action" disabled={props.disabled} onclick={select_odd}>{"Impare"}</button>
                    <button type="button" class="inline-action" disabled={props.disabled} onclick={select_even}>{"Pare"}</button>
                    <button type="button" class="inline-action" disabled={props.disabled} onclick={select_none}>{"Resetează"}</button>
                </div>
            </div>
            <div class="page-grid">
                {visible.iter().map(|page| {
                    let is_selected = props.selected.contains(&page.number);
                    let page_num = page.number;
                    let selected = props.selected.clone();
                    let on_change = props.on_change.clone();
                    let onclick = Callback::from(move |_| {
                        let mut next = selected.clone();
                        if !next.remove(&page_num) {
                            next.insert(page_num);
                        }
                        on_change.emit(next);
                    });
                    let (rw, rh, rx, ry) = thumb_rect(page.width, page.height);
                    let thumb_url = props.thumbnails.get(&page_num).cloned();
                    html! {
                        <button
                            type="button"
                            class={classes!("page-card", is_selected.then_some("selected"))}
                            aria-pressed={if is_selected { "true" } else { "false" }}
                            disabled={props.disabled}
                            onclick={onclick}
                        >
                            if let Some(url) = thumb_url {
                                <img
                                    class="page-thumb-img"
                                    src={url}
                                    alt={format!("Previzualizare pagina {page_num}")}
                                    loading="lazy"
                                />
                            } else {
                                <svg class="page-thumb" viewBox="0 0 64 64" aria-hidden="true">
                                    <rect
                                        x={format!("{rx:.1}")}
                                        y={format!("{ry:.1}")}
                                        width={format!("{rw:.1}")}
                                        height={format!("{rh:.1}")}
                                        class="thumb-paper"
                                    />
                                </svg>
                            }
                            <strong>{format!("Pag. {}", page.number)}</strong>
                            <small>{format!("{:.0}×{:.0}", page.width, page.height)}</small>
                            if page.rotation != 0 {
                                <span class="rot-badge">{format!("{}°", page.rotation)}</span>
                            }
                        </button>
                    }
                }).collect::<Html>()}
            </div>
            if truncated {
                <small class="visual-note">{format!("Se afișează primele {MAX_RENDERED_CARDS} din {total} pagini. Poți introduce orice interval manual mai jos.")}</small>
            }
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct ReorderGridProps {
    pub pages: Vec<PageInfo>,
    pub order: Vec<u32>,
    pub thumbnails: BTreeMap<u32, String>,
    pub disabled: bool,
    pub on_change: Callback<Vec<u32>>,
}

#[function_component(ReorderGrid)]
pub fn reorder_grid(props: &ReorderGridProps) -> Html {
    let total = props.pages.len();
    if total == 0 || total > MAX_RENDERED_CARDS {
        return Html::default();
    }
    let page_count = u32::try_from(total).unwrap_or(u32::MAX);
    let current = if props.order.len() == total {
        props.order.clone()
    } else {
        (1..=page_count).collect()
    };

    let reverse = {
        let on_change = props.on_change.clone();
        let current = current.clone();
        Callback::from(move |_| {
            let mut next = current.clone();
            next.reverse();
            on_change.emit(next);
        })
    };
    let reset = {
        let on_change = props.on_change.clone();
        Callback::from(move |_| on_change.emit((1..=page_count).collect()))
    };

    html! {
        <div class="visual-panel" aria-label="Reordonare vizuală a paginilor">
            <div class="field-row">
                <span class="field-label">{"Aranjare vizuală pagini"}</span>
                <div class="preset-row">
                    <button type="button" class="inline-action" disabled={props.disabled} onclick={reverse}>{"Inversează"}</button>
                    <button type="button" class="inline-action" disabled={props.disabled} onclick={reset}>{"Ordine inițială"}</button>
                </div>
            </div>
            <div class="page-grid">
                {current.iter().enumerate().map(|(position, &page_num)| {
                    let info = props.pages.iter().find(|page| page.number == page_num);
                    let (w, h) = info.map_or((595.0, 842.0), |page| (page.width, page.height));
                    let (rw, rh, rx, ry) = thumb_rect(w, h);
                    let move_left = {
                        let on_change = props.on_change.clone();
                        let current = current.clone();
                        Callback::from(move |_| {
                            if position > 0 {
                                let mut next = current.clone();
                                next.swap(position - 1, position);
                                on_change.emit(next);
                            }
                        })
                    };
                    let move_right = {
                        let on_change = props.on_change.clone();
                        let current = current.clone();
                        Callback::from(move |_| {
                            if position + 1 < current.len() {
                                let mut next = current.clone();
                                next.swap(position, position + 1);
                                on_change.emit(next);
                            }
                        })
                    };
                    let thumb_url = props.thumbnails.get(&page_num).cloned();
                    html! {
                        <div class="page-card reorder-card">
                            <span class="pos-badge">{format!("#{}", position + 1)}</span>
                            if let Some(url) = thumb_url {
                                <img
                                    class="page-thumb-img"
                                    src={url}
                                    alt={format!("Previzualizare pagina {page_num}")}
                                    loading="lazy"
                                />
                            } else {
                                <svg class="page-thumb" viewBox="0 0 64 64" aria-hidden="true">
                                    <rect
                                        x={format!("{rx:.1}")}
                                        y={format!("{ry:.1}")}
                                        width={format!("{rw:.1}")}
                                        height={format!("{rh:.1}")}
                                        class="thumb-paper"
                                    />
                                </svg>
                            }
                            <strong>{format!("Pag. {page_num}")}</strong>
                            <div class="reorder-controls">
                                <button type="button" class="icon-button" aria-label="Mută la stânga" disabled={props.disabled || position == 0} onclick={move_left}>{"←"}</button>
                                <button type="button" class="icon-button" aria-label="Mută la dreapta" disabled={props.disabled || position + 1 == current.len()} onclick={move_right}>{"→"}</button>
                            </div>
                        </div>
                    }
                }).collect::<Html>()}
            </div>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct CropPreviewProps {
    pub media_box: PdfRect,
    pub crop_box: Option<PdfRect>,
    pub preview_image: Option<String>,
    pub disabled: bool,
    pub on_change: Callback<PdfRect>,
}

#[function_component(CropPreview)]
pub fn crop_preview(props: &CropPreviewProps) -> Html {
    let media = props.media_box;
    let width = (media.right - media.left).max(1.0);
    let height = (media.top - media.bottom).max(1.0);
    let view_box = format!("0 0 {width:.1} {height:.1}");
    let drag_origin = use_state(|| None::<(f32, f32)>);

    let onpointerdown = {
        let drag_origin = drag_origin.clone();
        let disabled = props.disabled;
        Callback::from(move |event: PointerEvent| {
            if disabled {
                return;
            }
            if let Some(point) = pointer_to_pdf_coords(&event, media) {
                event.prevent_default();
                drag_origin.set(Some(point));
            }
        })
    };
    let onpointermove = {
        let drag_origin = drag_origin.clone();
        let on_change = props.on_change.clone();
        Callback::from(move |event: PointerEvent| {
            let Some((x0, y0)) = *drag_origin else {
                return;
            };
            if let Some((x1, y1)) = pointer_to_pdf_coords(&event, media)
                && let Some(rect) = normalized_rect(x0, y0, x1, y1, media)
            {
                on_change.emit(rect);
            }
        })
    };
    let finish_drag = {
        let drag_origin = drag_origin.clone();
        Callback::from(move |_: PointerEvent| drag_origin.set(None))
    };

    let crop_rect = props.crop_box.map(|rect| pdf_rect_to_svg(rect, media));

    html! {
        <div class="preview-box" aria-label="Previzualizare CropBox">
            <span class="field-label">{"Previzualizare interactivă · trage cu mouse-ul pentru a decupa"}</span>
            <svg
                class="preview-svg interactive-svg"
                viewBox={view_box}
                role="img"
                aria-label="Diagramă CropBox"
                onpointerdown={onpointerdown}
                onpointermove={onpointermove}
                onpointerup={finish_drag.clone()}
                onpointerleave={finish_drag}
            >
                <rect x="0" y="0" width={format!("{width:.1}")} height={format!("{height:.1}")} class="preview-media" />
                if let Some(url) = props.preview_image.clone() {
                    <image
                        href={url}
                        x="0"
                        y="0"
                        width={format!("{width:.1}")}
                        height={format!("{height:.1}")}
                        preserveAspectRatio="none"
                    />
                }
                if let Some((cx, cy, cw, ch)) = crop_rect {
                    <rect
                        x={format!("{cx:.1}")}
                        y={format!("{cy:.1}")}
                        width={format!("{cw:.1}")}
                        height={format!("{ch:.1}")}
                        class="preview-crop"
                    />
                }
            </svg>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct WatermarkPreviewProps {
    pub media_box: PdfRect,
    pub options: Option<WatermarkOptions>,
    pub preview_image: Option<String>,
    pub disabled: bool,
    pub on_move: Callback<(f32, f32)>,
}

#[function_component(WatermarkPreview)]
pub fn watermark_preview(props: &WatermarkPreviewProps) -> Html {
    let media = props.media_box;
    let width = (media.right - media.left).max(1.0);
    let height = (media.top - media.bottom).max(1.0);
    let view_box = format!("0 0 {width:.1} {height:.1}");
    let dragging = use_state(|| false);

    let onpointerdown = {
        let dragging = dragging.clone();
        let on_move = props.on_move.clone();
        let disabled = props.disabled;
        Callback::from(move |event: PointerEvent| {
            if disabled {
                return;
            }
            if let Some(point) = pointer_to_pdf_coords(&event, media) {
                event.prevent_default();
                dragging.set(true);
                on_move.emit(point);
            }
        })
    };
    let onpointermove = {
        let dragging = dragging.clone();
        let on_move = props.on_move.clone();
        Callback::from(move |event: PointerEvent| {
            if !*dragging {
                return;
            }
            if let Some(point) = pointer_to_pdf_coords(&event, media) {
                on_move.emit(point);
            }
        })
    };
    let stop_drag = {
        let dragging = dragging.clone();
        Callback::from(move |_: PointerEvent| dragging.set(false))
    };

    let overlay = props.options.as_ref().map(|opts| {
        let sx = opts.x - media.left;
        let sy = media.top - opts.y;
        let svg_angle = -opts.rotation_degrees;
        html! {
            <text
                x={format!("{sx:.1}")}
                y={format!("{sy:.1}")}
                font-size={format!("{:.1}", opts.font_size)}
                fill-opacity={format!("{:.2}", opts.opacity)}
                transform={format!("rotate({svg_angle:.1} {sx:.1} {sy:.1})")}
                class="preview-watermark-text"
            >
                {&opts.text}
            </text>
        }
    });

    html! {
        <div class="preview-box" aria-label="Previzualizare Watermark">
            <span class="field-label">{"Previzualizare interactivă · click sau trage pentru a muta watermark-ul"}</span>
            <svg
                class="preview-svg interactive-svg"
                viewBox={view_box}
                role="img"
                aria-label="Diagramă watermark"
                onpointerdown={onpointerdown}
                onpointermove={onpointermove}
                onpointerup={stop_drag.clone()}
                onpointerleave={stop_drag}
            >
                <rect x="0" y="0" width={format!("{width:.1}")} height={format!("{height:.1}")} class="preview-media" />
                if let Some(url) = props.preview_image.clone() {
                    <image
                        href={url}
                        x="0"
                        y="0"
                        width={format!("{width:.1}")}
                        height={format!("{height:.1}")}
                        preserveAspectRatio="none"
                    />
                }
                {overlay}
            </svg>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct RedactPreviewProps {
    pub page_number: u32,
    pub media_box: PdfRect,
    pub regions: Vec<RedactionRegion>,
    pub preview_image: Option<String>,
    pub disabled: bool,
    pub on_add_region: Callback<RedactionRegion>,
}

#[function_component(RedactPreview)]
pub fn redact_preview(props: &RedactPreviewProps) -> Html {
    let media = props.media_box;
    let width = (media.right - media.left).max(1.0);
    let height = (media.top - media.bottom).max(1.0);
    let view_box = format!("0 0 {width:.1} {height:.1}");
    let drag_origin = use_state(|| None::<(f32, f32)>);
    let draft_rect = use_state(|| None::<PdfRect>);

    let onpointerdown = {
        let drag_origin = drag_origin.clone();
        let draft_rect = draft_rect.clone();
        let disabled = props.disabled;
        Callback::from(move |event: PointerEvent| {
            if disabled {
                return;
            }
            if let Some(point) = pointer_to_pdf_coords(&event, media) {
                event.prevent_default();
                drag_origin.set(Some(point));
                draft_rect.set(None);
            }
        })
    };
    let onpointermove = {
        let drag_origin = drag_origin.clone();
        let draft_rect = draft_rect.clone();
        Callback::from(move |event: PointerEvent| {
            let Some((x0, y0)) = *drag_origin else {
                return;
            };
            if let Some((x1, y1)) = pointer_to_pdf_coords(&event, media) {
                draft_rect.set(normalized_rect(x0, y0, x1, y1, media));
            }
        })
    };
    let commit_drag = {
        let drag_origin = drag_origin.clone();
        let draft_rect = draft_rect.clone();
        let on_add_region = props.on_add_region.clone();
        let page_number = props.page_number;
        Callback::from(move |_: PointerEvent| {
            if let Some(rectangle) = *draft_rect {
                on_add_region.emit(RedactionRegion {
                    page: page_number,
                    rectangle,
                });
            }
            drag_origin.set(None);
            draft_rect.set(None);
        })
    };

    let page_boxes = props
        .regions
        .iter()
        .filter(|region| region.page == props.page_number)
        .map(|region| pdf_rect_to_svg(region.rectangle, media))
        .collect::<Vec<_>>();
    let draft_svg = (*draft_rect).map(|rect| pdf_rect_to_svg(rect, media));

    html! {
        <div class="preview-box" aria-label="Editor vizual redactare">
            <span class="field-label">{format!("Pagina {} · trage pentru a desena o zonă de redactare", props.page_number)}</span>
            <svg
                class="preview-svg interactive-svg"
                viewBox={view_box}
                role="img"
                aria-label="Diagramă redactare"
                onpointerdown={onpointerdown}
                onpointermove={onpointermove}
                onpointerup={commit_drag.clone()}
                onpointerleave={commit_drag}
            >
                <rect x="0" y="0" width={format!("{width:.1}")} height={format!("{height:.1}")} class="preview-media" />
                if let Some(url) = props.preview_image.clone() {
                    <image
                        href={url}
                        x="0"
                        y="0"
                        width={format!("{width:.1}")}
                        height={format!("{height:.1}")}
                        preserveAspectRatio="none"
                    />
                }
                {page_boxes.into_iter().map(|(x, y, w, h)| html! {
                    <rect
                        x={format!("{x:.1}")}
                        y={format!("{y:.1}")}
                        width={format!("{w:.1}")}
                        height={format!("{h:.1}")}
                        class="preview-redact"
                    />
                }).collect::<Html>()}
                if let Some((x, y, w, h)) = draft_svg {
                    <rect
                        x={format!("{x:.1}")}
                        y={format!("{y:.1}")}
                        width={format!("{w:.1}")}
                        height={format!("{h:.1}")}
                        class="preview-crop"
                    />
                }
            </svg>
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct SignPreviewProps {
    pub page_number: u32,
    pub media_box: PdfRect,
    pub stamp_rect: Option<PdfRect>,
    pub signer_name: String,
    pub preview_image: Option<String>,
    pub disabled: bool,
    pub on_change: Callback<PdfRect>,
}

#[function_component(SignPreview)]
pub fn sign_preview(props: &SignPreviewProps) -> Html {
    let media = props.media_box;
    let width = (media.right - media.left).max(1.0);
    let height = (media.top - media.bottom).max(1.0);
    let view_box = format!("0 0 {width:.1} {height:.1}");
    let drag_origin = use_state(|| None::<(f32, f32)>);

    let onpointerdown = {
        let drag_origin = drag_origin.clone();
        let disabled = props.disabled;
        Callback::from(move |event: PointerEvent| {
            if disabled {
                return;
            }
            if let Some(point) = pointer_to_pdf_coords(&event, media) {
                event.prevent_default();
                drag_origin.set(Some(point));
            }
        })
    };
    let onpointermove = {
        let drag_origin = drag_origin.clone();
        let on_change = props.on_change.clone();
        Callback::from(move |event: PointerEvent| {
            let Some((x0, y0)) = *drag_origin else {
                return;
            };
            if let Some((x1, y1)) = pointer_to_pdf_coords(&event, media)
                && let Some(rect) = normalized_rect(x0, y0, x1, y1, media)
                && rect.right - rect.left >= 40.0
                && rect.top - rect.bottom >= 20.0
            {
                on_change.emit(rect);
            }
        })
    };
    let stop_drag = {
        let drag_origin = drag_origin.clone();
        Callback::from(move |_: PointerEvent| drag_origin.set(None))
    };

    let stamp_svg = props.stamp_rect.map(|rect| pdf_rect_to_svg(rect, media));

    html! {
        <div class="preview-box" aria-label="Poziționare ștampilă semnătură">
            <span class="field-label">{format!("Pagina {} · trage pe pagină pentru a poziționa ștampila de semnătură", props.page_number)}</span>
            <svg
                class="preview-svg interactive-svg"
                viewBox={view_box}
                role="img"
                aria-label="Diagramă ștampilă semnătură"
                onpointerdown={onpointerdown}
                onpointermove={onpointermove}
                onpointerup={stop_drag.clone()}
                onpointerleave={stop_drag}
            >
                <rect x="0" y="0" width={format!("{width:.1}")} height={format!("{height:.1}")} class="preview-media" />
                if let Some(url) = props.preview_image.clone() {
                    <image
                        href={url}
                        x="0"
                        y="0"
                        width={format!("{width:.1}")}
                        height={format!("{height:.1}")}
                        preserveAspectRatio="none"
                    />
                }
                if let Some((sx, sy, sw, sh)) = stamp_svg {
                    <rect
                        x={format!("{sx:.1}")}
                        y={format!("{sy:.1}")}
                        width={format!("{sw:.1}")}
                        height={format!("{sh:.1}")}
                        class="preview-sign"
                    />
                    <text
                        x={format!("{:.1}", sx + 6.0)}
                        y={format!("{:.1}", sy + (sh * 0.55).min(24.0))}
                        font-size={format!("{:.1}", (sh * 0.24).clamp(7.0, 12.0))}
                        class="preview-sign-text"
                    >
                        {if props.signer_name.trim().is_empty() { "Semnat digital" } else { props.signer_name.trim() }}
                    </text>
                }
            </svg>
        </div>
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnnotateToolMode {
    Text,
    Highlight,
    Rectangle,
    Freehand,
}

#[derive(Properties, PartialEq)]
pub struct AnnotateCanvasProps {
    pub page_number: u32,
    pub media_box: PdfRect,
    pub mode: AnnotateToolMode,
    pub text_value: String,
    pub font_size: f32,
    pub stroke_width: f32,
    pub color_rgb: [f32; 3],
    pub annotations: Vec<AnnotationItem>,
    pub preview_image: Option<String>,
    pub disabled: bool,
    pub on_add: Callback<AnnotationItem>,
}

#[function_component(AnnotateCanvas)]
pub fn annotate_canvas(props: &AnnotateCanvasProps) -> Html {
    let media = props.media_box;
    let width = (media.right - media.left).max(1.0);
    let height = (media.top - media.bottom).max(1.0);
    let view_box = format!("0 0 {width:.1} {height:.1}");

    let drag_origin = use_state(|| None::<(f32, f32)>);
    let draft_rect = use_state(|| None::<PdfRect>);
    let draft_points = use_state(Vec::<[f32; 2]>::new);

    let onpointerdown = {
        let mode = props.mode;
        let page_number = props.page_number;
        let text_value = props.text_value.clone();
        let font_size = props.font_size;
        let color_rgb = props.color_rgb;
        let disabled = props.disabled;
        let on_add = props.on_add.clone();
        let drag_origin = drag_origin.clone();
        let draft_rect = draft_rect.clone();
        let draft_points = draft_points.clone();
        Callback::from(move |event: PointerEvent| {
            if disabled {
                return;
            }
            let Some((px, py)) = pointer_to_pdf_coords(&event, media) else {
                return;
            };
            event.prevent_default();
            match mode {
                AnnotateToolMode::Text => {
                    let trimmed = text_value.trim();
                    if !trimmed.is_empty() {
                        on_add.emit(AnnotationItem::Text {
                            page: page_number,
                            x: px,
                            y: py,
                            text: trimmed.to_owned(),
                            font_size,
                            color: color_rgb,
                            opacity: 1.0,
                        });
                    }
                }
                AnnotateToolMode::Highlight | AnnotateToolMode::Rectangle => {
                    drag_origin.set(Some((px, py)));
                    draft_rect.set(None);
                }
                AnnotateToolMode::Freehand => {
                    drag_origin.set(Some((px, py)));
                    draft_points.set(vec![[px, py]]);
                }
            }
        })
    };

    let onpointermove = {
        let mode = props.mode;
        let drag_origin = drag_origin.clone();
        let draft_rect = draft_rect.clone();
        let draft_points = draft_points.clone();
        Callback::from(move |event: PointerEvent| {
            let Some((x0, y0)) = *drag_origin else {
                return;
            };
            let Some((x1, y1)) = pointer_to_pdf_coords(&event, media) else {
                return;
            };
            match mode {
                AnnotateToolMode::Highlight | AnnotateToolMode::Rectangle => {
                    draft_rect.set(normalized_rect(x0, y0, x1, y1, media));
                }
                AnnotateToolMode::Freehand => {
                    let mut pts = (*draft_points).clone();
                    let far_enough = pts.last().is_none_or(|last| {
                        let dx = last[0] - x1;
                        let dy = last[1] - y1;
                        dx * dx + dy * dy >= 12.0
                    });
                    if far_enough && pts.len() < 1500 {
                        pts.push([x1, y1]);
                        draft_points.set(pts);
                    }
                }
                AnnotateToolMode::Text => {}
            }
        })
    };

    let finish_draw = {
        let mode = props.mode;
        let page_number = props.page_number;
        let color_rgb = props.color_rgb;
        let stroke_width = props.stroke_width;
        let drag_origin = drag_origin.clone();
        let draft_rect = draft_rect.clone();
        let draft_points = draft_points.clone();
        let on_add = props.on_add.clone();
        Callback::from(move |_: PointerEvent| {
            if drag_origin.is_none() {
                return;
            }
            match mode {
                AnnotateToolMode::Highlight => {
                    if let Some(rectangle) = *draft_rect {
                        on_add.emit(AnnotationItem::Highlight {
                            page: page_number,
                            rectangle,
                            color: color_rgb,
                            opacity: 0.45,
                        });
                    }
                }
                AnnotateToolMode::Rectangle => {
                    if let Some(rectangle) = *draft_rect {
                        on_add.emit(AnnotationItem::Rectangle {
                            page: page_number,
                            rectangle,
                            stroke_color: color_rgb,
                            fill_color: None,
                            line_width: stroke_width,
                            opacity: 1.0,
                        });
                    }
                }
                AnnotateToolMode::Freehand => {
                    if draft_points.len() >= 2 {
                        on_add.emit(AnnotationItem::Freehand {
                            page: page_number,
                            points: (*draft_points).clone(),
                            stroke_color: color_rgb,
                            line_width: stroke_width,
                            opacity: 1.0,
                        });
                    }
                }
                AnnotateToolMode::Text => {}
            }
            drag_origin.set(None);
            draft_rect.set(None);
            draft_points.set(Vec::new());
        })
    };

    let draft_rect_svg = (*draft_rect).map(|r| pdf_rect_to_svg(r, media));
    let draft_poly_str = points_to_svg_polyline(&draft_points, media);
    let hint = match props.mode {
        AnnotateToolMode::Text => "Click pe pagină pentru a plasa textul",
        AnnotateToolMode::Highlight => "Trage pentru a evidenția (highlight transparent)",
        AnnotateToolMode::Rectangle => "Trage pentru a desena un dreptunghi",
        AnnotateToolMode::Freehand => "Ține apăsat și desenează liber / semnează olograf",
    };

    html! {
        <div class="preview-box" aria-label="Canvas adnotare PDF">
            <span class="field-label">{format!("Pagina {} · {hint}", props.page_number)}</span>
            <svg
                class="preview-svg interactive-svg annotate-svg"
                viewBox={view_box}
                role="img"
                aria-label="Canvas interactiv de adnotare"
                onpointerdown={onpointerdown}
                onpointermove={onpointermove}
                onpointerup={finish_draw.clone()}
                onpointerleave={finish_draw}
            >
                <rect x="0" y="0" width={format!("{width:.1}")} height={format!("{height:.1}")} class="preview-media" />
                if let Some(url) = props.preview_image.clone() {
                    <image
                        href={url}
                        x="0"
                        y="0"
                        width={format!("{width:.1}")}
                        height={format!("{height:.1}")}
                        preserveAspectRatio="none"
                    />
                }
                {props.annotations.iter().map(|item| render_annotation_svg(item, props.page_number, media)).collect::<Html>()}
                if let Some((x, y, w, h)) = draft_rect_svg {
                    <rect
                        x={format!("{x:.1}")}
                        y={format!("{y:.1}")}
                        width={format!("{w:.1}")}
                        height={format!("{h:.1}")}
                        fill={if props.mode == AnnotateToolMode::Highlight { rgb_hex(props.color_rgb) } else { "none".to_owned() }}
                        fill-opacity={if props.mode == AnnotateToolMode::Highlight { "0.42" } else { "0" }}
                        stroke={rgb_hex(props.color_rgb)}
                        stroke-width={format!("{:.1}", props.stroke_width)}
                    />
                }
                if !draft_poly_str.is_empty() {
                    <polyline
                        points={draft_poly_str}
                        fill="none"
                        stroke={rgb_hex(props.color_rgb)}
                        stroke-width={format!("{:.1}", props.stroke_width)}
                        stroke-linecap="round"
                        stroke-linejoin="round"
                    />
                }
            </svg>
        </div>
    }
}

fn render_annotation_svg(item: &AnnotationItem, page_number: u32, media: PdfRect) -> Html {
    match item {
        AnnotationItem::Text {
            page,
            x,
            y,
            text,
            font_size,
            color,
            opacity,
        } if *page == page_number => {
            let sx = *x - media.left;
            let sy = media.top - *y;
            html! {
                <text
                    x={format!("{sx:.1}")}
                    y={format!("{sy:.1}")}
                    font-size={format!("{font_size:.1}")}
                    fill={rgb_hex(*color)}
                    fill-opacity={format!("{opacity:.2}")}
                    class="preview-ann-text"
                >
                    {text}
                </text>
            }
        }
        AnnotationItem::Highlight {
            page,
            rectangle,
            color,
            opacity,
        } if *page == page_number => {
            let (x, y, w, h) = pdf_rect_to_svg(*rectangle, media);
            html! {
                <rect
                    x={format!("{x:.1}")}
                    y={format!("{y:.1}")}
                    width={format!("{w:.1}")}
                    height={format!("{h:.1}")}
                    fill={rgb_hex(*color)}
                    fill-opacity={format!("{opacity:.2}")}
                />
            }
        }
        AnnotationItem::Rectangle {
            page,
            rectangle,
            stroke_color,
            line_width,
            opacity,
            ..
        } if *page == page_number => {
            let (x, y, w, h) = pdf_rect_to_svg(*rectangle, media);
            html! {
                <rect
                    x={format!("{x:.1}")}
                    y={format!("{y:.1}")}
                    width={format!("{w:.1}")}
                    height={format!("{h:.1}")}
                    fill="none"
                    stroke={rgb_hex(*stroke_color)}
                    stroke-width={format!("{line_width:.1}")}
                    stroke-opacity={format!("{opacity:.2}")}
                />
            }
        }
        AnnotationItem::Freehand {
            page,
            points,
            stroke_color,
            line_width,
            opacity,
        } if *page == page_number => {
            let poly = points_to_svg_polyline(points, media);
            html! {
                <polyline
                    points={poly}
                    fill="none"
                    stroke={rgb_hex(*stroke_color)}
                    stroke-width={format!("{line_width:.1}")}
                    stroke-opacity={format!("{opacity:.2}")}
                    stroke-linecap="round"
                    stroke-linejoin="round"
                />
            }
        }
        _ => Html::default(),
    }
}

fn points_to_svg_polyline(points: &[[f32; 2]], media: PdfRect) -> String {
    points
        .iter()
        .map(|pt| format!("{:.1},{:.1}", pt[0] - media.left, media.top - pt[1]))
        .collect::<Vec<_>>()
        .join(" ")
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn rgb_hex(rgb: [f32; 3]) -> String {
    let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[allow(clippy::cast_possible_truncation)]
fn pointer_to_pdf_coords(event: &PointerEvent, media: PdfRect) -> Option<(f32, f32)> {
    let element = event.current_target()?.dyn_into::<Element>().ok()?;
    let bounds = element.get_bounding_client_rect();
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return None;
    }
    let rx =
        ((f64::from(event.client_x()) - bounds.left()) / bounds.width()).clamp(0.0, 1.0) as f32;
    let ry =
        ((f64::from(event.client_y()) - bounds.top()) / bounds.height()).clamp(0.0, 1.0) as f32;
    let pdf_x = media.left + rx * (media.right - media.left);
    let pdf_y = media.top - ry * (media.top - media.bottom);
    Some((pdf_x.round(), pdf_y.round()))
}

fn normalized_rect(x0: f32, y0: f32, x1: f32, y1: f32, media: PdfRect) -> Option<PdfRect> {
    let left = x0.min(x1).clamp(media.left, media.right);
    let right = x0.max(x1).clamp(media.left, media.right);
    let bottom = y0.min(y1).clamp(media.bottom, media.top);
    let top = y0.max(y1).clamp(media.bottom, media.top);
    if right - left < 8.0 || top - bottom < 8.0 {
        return None;
    }
    Some(PdfRect {
        left,
        bottom,
        right,
        top,
    })
}

fn pdf_rect_to_svg(rect: PdfRect, media: PdfRect) -> (f32, f32, f32, f32) {
    let width = (media.right - media.left).max(1.0);
    let height = (media.top - media.bottom).max(1.0);
    let x = (rect.left - media.left).clamp(0.0, width);
    let y = (media.top - rect.top).clamp(0.0, height);
    let w = (rect.right - rect.left).clamp(0.0, width - x);
    let h = (rect.top - rect.bottom).clamp(0.0, height - y);
    (x, y, w, h)
}

fn thumb_rect(width: f32, height: f32) -> (f32, f32, f32, f32) {
    let max_dim = 50.0_f32;
    let safe_w = width.max(1.0);
    let safe_h = height.max(1.0);
    let scale = (max_dim / safe_w).min(max_dim / safe_h);
    let rw = (safe_w * scale).max(10.0);
    let rh = (safe_h * scale).max(10.0);
    (rw, rh, (64.0 - rw) * 0.5, (64.0 - rh) * 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacts_and_expands_page_ranges_cleanly() {
        let set = BTreeSet::from([1, 2, 3, 5, 7, 8, 12]);
        assert_eq!(pages_to_range_string(&set), "1-3, 5, 7-8, 12");
        assert_eq!(pages_to_range_string(&BTreeSet::new()), "");

        let expanded = expand_ranges(
            &[
                PageRange { start: 1, end: 3 },
                PageRange { start: 5, end: 5 },
                PageRange { start: 10, end: 20 },
            ],
            12,
        );
        assert_eq!(expanded, BTreeSet::from([1, 2, 3, 5, 10, 11, 12]));
    }

    #[test]
    fn normalizes_drag_rectangles_and_rejects_tiny_clicks() {
        let media = PdfRect {
            left: 0.0,
            bottom: 0.0,
            right: 595.0,
            top: 842.0,
        };
        assert_eq!(normalized_rect(100.0, 100.0, 103.0, 104.0, media), None);
        let rect = normalized_rect(300.0, 600.0, 100.0, 400.0, media).expect("valid drag rect");
        assert!((rect.left - 100.0).abs() < 0.01);
        assert!((rect.bottom - 400.0).abs() < 0.01);
        assert!((rect.right - 300.0).abs() < 0.01);
        assert!((rect.top - 600.0).abs() < 0.01);
    }
}
