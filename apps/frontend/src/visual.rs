//! CSP-safe SVG visual components (no inline `style=` attributes) for
//! interactive page selection, visual page reordering, `CropBox` preview, and
//! live watermark geometry preview.

use std::collections::BTreeSet;

use yew::prelude::*;

use crate::worker::{PageInfo, PageRange, PdfRect, WatermarkOptions};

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
                    html! {
                        <button
                            type="button"
                            class={classes!("page-card", is_selected.then_some("selected"))}
                            aria-pressed={if is_selected { "true" } else { "false" }}
                            disabled={props.disabled}
                            onclick={onclick}
                        >
                            <svg class="page-thumb" viewBox="0 0 64 64" aria-hidden="true">
                                <rect
                                    x={format!("{rx:.1}")}
                                    y={format!("{ry:.1}")}
                                    width={format!("{rw:.1}")}
                                    height={format!("{rh:.1}")}
                                    class="thumb-paper"
                                />
                            </svg>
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
                    html! {
                        <div class="page-card reorder-card">
                            <span class="pos-badge">{format!("#{}", position + 1)}</span>
                            <svg class="page-thumb" viewBox="0 0 64 64" aria-hidden="true">
                                <rect
                                    x={format!("{rx:.1}")}
                                    y={format!("{ry:.1}")}
                                    width={format!("{rw:.1}")}
                                    height={format!("{rh:.1}")}
                                    class="thumb-paper"
                                />
                            </svg>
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
}

#[function_component(CropPreview)]
pub fn crop_preview(props: &CropPreviewProps) -> Html {
    let media = props.media_box;
    let width = (media.right - media.left).max(1.0);
    let height = (media.top - media.bottom).max(1.0);
    let view_box = format!("0 0 {width:.1} {height:.1}");

    let crop_rect = props.crop_box.map(|rect| {
        let cx = (rect.left - media.left).clamp(0.0, width);
        let cy = (media.top - rect.top).clamp(0.0, height);
        let cw = (rect.right - rect.left).clamp(0.0, width - cx);
        let ch = (rect.top - rect.bottom).clamp(0.0, height - cy);
        (cx, cy, cw, ch)
    });

    html! {
        <div class="preview-box" aria-label="Previzualizare CropBox">
            <span class="field-label">{"Previzualizare decupare (MediaBox → CropBox)"}</span>
            <svg class="preview-svg" viewBox={view_box} role="img" aria-label="Diagramă CropBox">
                <rect x="0" y="0" width={format!("{width:.1}")} height={format!("{height:.1}")} class="preview-media" />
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
}

#[function_component(WatermarkPreview)]
pub fn watermark_preview(props: &WatermarkPreviewProps) -> Html {
    let media = props.media_box;
    let width = (media.right - media.left).max(1.0);
    let height = (media.top - media.bottom).max(1.0);
    let view_box = format!("0 0 {width:.1} {height:.1}");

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
            <span class="field-label">{"Previzualizare poziție watermark"}</span>
            <svg class="preview-svg" viewBox={view_box} role="img" aria-label="Diagramă watermark">
                <rect x="0" y="0" width={format!("{width:.1}")} height={format!("{height:.1}")} class="preview-media" />
                {overlay}
            </svg>
        </div>
    }
}

fn thumb_rect(width: f32, height: f32) -> (f32, f32, f32, f32) {
    let max_dim = 50.0_f32;
    let safe_w = width.max(1.0);
    let safe_h = height.max(1.0);
    let scale = (max_dim / safe_w).min(max_dim / safe_h);
    let rw = (safe_w * scale).max(10.0);
    let rh = (safe_h * scale).max(10.0);
    ((rw), (rh), (64.0 - rw) * 0.5, (64.0 - rh) * 0.5)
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
}
