use std::sync::Arc;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use serde::{Deserialize, Serialize};

use crate::extract_images::encode_png;
use crate::{Error, MAX_INPUT_BYTES, RenderedPage, Result, load_document, validate_input_size};

/// Maximum number of pages compared in a single visual diff request.
pub const MAX_COMPARE_PAGES: usize = 32;

const DEFAULT_DPI: f32 = 108.0;
const MIN_DPI: f32 = 36.0;
const MAX_DPI: f32 = 200.0;
const MAX_EDGE_PX: f32 = 1600.0;
const MAX_TOTAL_PIXELS: usize = 64_000_000;
const DEFAULT_THRESHOLD: u8 = 8;
const MAX_THRESHOLD: u8 = 64;

/// Configuration for visual pixel-by-pixel PDF comparison.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct CompareOptions {
    /// Rasterization resolution in DPI (`36.0..=200.0`, default `108.0`).
    #[serde(default = "default_dpi")]
    pub dpi: f32,
    /// Per-channel RGB difference threshold (`0..=64`, default `8`) to absorb
    /// minor sub-pixel anti-aliasing differences.
    #[serde(default = "default_threshold")]
    pub threshold: u8,
}

const fn default_dpi() -> f32 {
    DEFAULT_DPI
}

const fn default_threshold() -> u8 {
    DEFAULT_THRESHOLD
}

impl Default for CompareOptions {
    fn default() -> Self {
        Self {
            dpi: DEFAULT_DPI,
            threshold: DEFAULT_THRESHOLD,
        }
    }
}

/// Visual difference metrics for one page index.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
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
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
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

/// Rendered visual diff PNG for one page.
pub type ComparePageImage = RenderedPage;

/// Complete visual comparison output (structured metrics + diff PNGs).
#[derive(Clone, Debug, PartialEq)]
pub struct CompareResult {
    pub report: CompareReport,
    pub diff_images: Vec<ComparePageImage>,
}

struct RenderedBuffer {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Visually compare two PDF documents page by page using pure-Rust `hayro`
/// rasterization.
///
/// Unchanged areas are dimmed to light grayscale for context, removed ink is
/// highlighted in red, added ink in blue, and shifted colors in magenta.
///
/// # Errors
///
/// Returns an error for invalid options, oversized/malformed/encrypted PDFs,
/// empty PDFs, or documents exceeding [`MAX_COMPARE_PAGES`] pages or the pixel
/// memory budget.
#[allow(clippy::too_many_lines)]
pub fn compare_pdfs(
    first_pdf: &[u8],
    second_pdf: &[u8],
    options: &CompareOptions,
) -> Result<CompareResult> {
    validate_input_size([first_pdf, second_pdf])?;
    validate_options(*options)?;

    let pdf_a = load_hayro_pdf(first_pdf, 0)?;
    let pdf_b = load_hayro_pdf(second_pdf, 1)?;
    let pages_a = pdf_a.pages();
    let pages_b = pdf_b.pages();
    if pages_a.is_empty() {
        return Err(Error::EmptyPdf { input_index: 0 });
    }
    if pages_b.is_empty() {
        return Err(Error::EmptyPdf { input_index: 1 });
    }

    let max_pages = pages_a.len().max(pages_b.len());
    if max_pages > MAX_COMPARE_PAGES {
        return Err(Error::CompareFailed {
            reason: format!(
                "visual comparison is limited to {MAX_COMPARE_PAGES} pages per request (got {max_pages})"
            ),
        });
    }

    let cache_a = RenderCache::new();
    let cache_b = RenderCache::new();
    let interpreter_settings = InterpreterSettings::default();
    let render_settings = RenderSettings::default();

    let mut summaries = Vec::with_capacity(max_pages);
    let mut diff_images = Vec::with_capacity(max_pages);
    let mut total_pixels_budget = 0_usize;
    let mut total_png_bytes = 0_usize;
    let mut agg_changed = 0_u64;
    let mut agg_total = 0_u64;
    let mut identical_pages = 0_u32;

    for idx in 0..max_pages {
        let page_number = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        let dimensions_a = pages_a
            .get(idx)
            .map(hayro::hayro_syntax::page::Page::render_dimensions);
        let dimensions_b = pages_b
            .get(idx)
            .map(hayro::hayro_syntax::page::Page::render_dimensions);
        let scale = comparison_scale(dimensions_a, dimensions_b, options.dpi)?;
        let buf_a = pages_a
            .get(idx)
            .map(|page| {
                render_page_rgba(
                    page,
                    &cache_a,
                    &interpreter_settings,
                    render_settings,
                    scale,
                )
            })
            .transpose()?;
        let buf_b = pages_b
            .get(idx)
            .map(|page| {
                render_page_rgba(
                    page,
                    &cache_b,
                    &interpreter_settings,
                    render_settings,
                    scale,
                )
            })
            .transpose()?;

        let (width, height) = combined_dimensions(buf_a.as_ref(), buf_b.as_ref())?;
        let pixel_count = (width as usize).saturating_mul(height as usize);
        total_pixels_budget = total_pixels_budget.saturating_add(pixel_count);
        if total_pixels_budget > MAX_TOTAL_PIXELS {
            return Err(Error::CompareFailed {
                reason: format!(
                    "comparison exceeded the {MAX_TOTAL_PIXELS} pixel memory budget; lower DPI"
                ),
            });
        }

        let (rgb, changed_pixels) = build_diff_rgb(
            width,
            height,
            buf_a.as_ref(),
            buf_b.as_ref(),
            options.threshold,
        );
        let total_pixels = u64::from(width) * u64::from(height);
        let dimensions_changed = dimensions_a != dimensions_b;
        let identical =
            buf_a.is_some() && buf_b.is_some() && !dimensions_changed && changed_pixels == 0;
        if identical {
            identical_pages = identical_pages.saturating_add(1);
        }
        agg_changed = agg_changed.saturating_add(changed_pixels);
        agg_total = agg_total.saturating_add(total_pixels);

        let png = encode_png(width, height, 3, &rgb, None)?;
        total_png_bytes = total_png_bytes.saturating_add(png.len());
        if total_png_bytes > MAX_INPUT_BYTES {
            return Err(Error::InputTooLarge {
                max_bytes: MAX_INPUT_BYTES,
            });
        }

        summaries.push(ComparePageSummary {
            page_number,
            present_in_first: buf_a.is_some(),
            present_in_second: buf_b.is_some(),
            dimensions_changed,
            width,
            height,
            changed_pixels,
            total_pixels,
            diff_percent: percent_rounded(changed_pixels, total_pixels),
            identical,
        });
        diff_images.push(ComparePageImage {
            page_number,
            name: format!("diff-page-{page_number}.png"),
            width,
            height,
            bytes: png,
        });
    }

    let compared_pages = u32::try_from(max_pages).unwrap_or(u32::MAX);
    let changed_pages = compared_pages.saturating_sub(identical_pages);
    let report = CompareReport {
        page_count_a: u32::try_from(pages_a.len()).unwrap_or(u32::MAX),
        page_count_b: u32::try_from(pages_b.len()).unwrap_or(u32::MAX),
        compared_pages,
        identical_pages,
        changed_pages,
        overall_diff_percent: percent_rounded(agg_changed, agg_total),
        all_identical: changed_pages == 0,
        pages: summaries,
    };

    Ok(CompareResult {
        report,
        diff_images,
    })
}

fn validate_options(options: CompareOptions) -> Result<()> {
    if !options.dpi.is_finite() || !(MIN_DPI..=MAX_DPI).contains(&options.dpi) {
        return Err(Error::CompareFailed {
            reason: format!("DPI must be between {MIN_DPI} and {MAX_DPI}"),
        });
    }
    if options.threshold > MAX_THRESHOLD {
        return Err(Error::CompareFailed {
            reason: format!("threshold must be between 0 and {MAX_THRESHOLD}"),
        });
    }
    Ok(())
}

fn load_hayro_pdf(bytes: &[u8], input_index: usize) -> Result<Pdf> {
    // The renderer accepts an empty user password. Apply the engine's
    // encrypted-input policy first, including owner-only restrictions.
    load_document(bytes, input_index)?;
    Pdf::new(Arc::new(bytes.to_vec())).map_err(|error| match error {
        LoadPdfError::Decryption(_) => Error::EncryptedPdf { input_index },
        LoadPdfError::Invalid => Error::InvalidPdf {
            input_index,
            reason: "could not parse PDF for comparison".to_owned(),
        },
    })
}

fn comparison_scale(a: Option<(f32, f32)>, b: Option<(f32, f32)>, dpi: f32) -> Result<f32> {
    let mut longest = 0.0_f32;
    let mut shortest = f32::INFINITY;
    for (width, height) in a.into_iter().chain(b) {
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err(Error::CompareFailed {
                reason: "PDF page has invalid dimensions".to_owned(),
            });
        }
        longest = longest.max(width).max(height);
        shortest = shortest.min(width).min(height);
    }
    // Use the same physical scale for both pages, including when capped.
    let scale = (dpi / 72.0).min(MAX_EDGE_PX / longest);
    if shortest * scale < 1.0 {
        return Err(Error::CompareFailed {
            reason: "page dimensions exceed the supported comparison aspect ratio".to_owned(),
        });
    }
    Ok(scale)
}

fn render_page_rgba<'a>(
    page: &'a hayro::hayro_syntax::page::Page<'a>,
    cache: &RenderCache<'a>,
    interpreter_settings: &InterpreterSettings,
    render_settings: RenderSettings,
    scale: f32,
) -> Result<RenderedBuffer> {
    let pixmap = hayro::render(
        page,
        cache,
        interpreter_settings,
        &render_settings,
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let width = u32::from(pixmap.width());
    let height = u32::from(pixmap.height());
    if width == 0 || height == 0 {
        return Err(Error::CompareFailed {
            reason: "page rendered to an empty bitmap".to_owned(),
        });
    }
    Ok(RenderedBuffer {
        width,
        height,
        rgba: pixmap.data_as_u8_slice().to_vec(),
    })
}

fn combined_dimensions(
    a: Option<&RenderedBuffer>,
    b: Option<&RenderedBuffer>,
) -> Result<(u32, u32)> {
    let (wa, ha) = a.map_or((0, 0), |buf| (buf.width, buf.height));
    let (wb, hb) = b.map_or((0, 0), |buf| (buf.width, buf.height));
    let width = wa.max(wb);
    let height = ha.max(hb);
    if width == 0 || height == 0 {
        return Err(Error::CompareFailed {
            reason: "empty page comparison canvas".to_owned(),
        });
    }
    Ok((width, height))
}

fn build_diff_rgb(
    width: u32,
    height: u32,
    buf_a: Option<&RenderedBuffer>,
    buf_b: Option<&RenderedBuffer>,
    threshold: u8,
) -> (Vec<u8>, u64) {
    let w = width as usize;
    let h = height as usize;
    let mut rgb = vec![255_u8; w * h * 3];
    let mut changed = 0_u64;

    for y in 0..h {
        for x in 0..w {
            let px_a = sample_rgb(buf_a, x, y);
            let px_b = sample_rgb(buf_b, x, y);
            let out_idx = (y * w + x) * 3;
            let (red, green, blue, is_diff) = diff_pixel(px_a, px_b, threshold);
            if is_diff {
                changed += 1;
            }
            rgb[out_idx] = red;
            rgb[out_idx + 1] = green;
            rgb[out_idx + 2] = blue;
        }
    }

    (rgb, changed)
}

#[inline]
fn sample_rgb(buf: Option<&RenderedBuffer>, x: usize, y: usize) -> Option<[u8; 3]> {
    let buf = buf?;
    let w = buf.width as usize;
    let h = buf.height as usize;
    if x >= w || y >= h {
        return None;
    }
    let idx = (y * w + x) * 4;
    Some([buf.rgba[idx], buf.rgba[idx + 1], buf.rgba[idx + 2]])
}

#[inline]
fn diff_pixel(a: Option<[u8; 3]>, b: Option<[u8; 3]>, threshold: u8) -> (u8, u8, u8, bool) {
    match (a, b) {
        (Some([ra, ga, ba]), Some([rb, gb, bb])) => {
            let delta = ra.abs_diff(rb).max(ga.abs_diff(gb)).max(ba.abs_diff(bb));
            if delta > threshold {
                let luma_a = luma(ra, ga, ba);
                let luma_b = luma(rb, gb, bb);
                if luma_a.saturating_add(12) < luma_b {
                    // Ink removed in second PDF -> red
                    (220, 38, 38, true)
                } else if luma_b.saturating_add(12) < luma_a {
                    // Ink added in second PDF -> blue
                    (37, 99, 235, true)
                } else {
                    // Color shift at similar brightness -> magenta
                    (219, 39, 119, true)
                }
            } else {
                // Dim unchanged context to soft light grayscale.
                let gray = luma(rb, gb, bb);
                let soft = 175_u16 + ((u16::from(gray) * 80) >> 8);
                let val = u8::try_from(soft.min(255)).unwrap_or(255);
                (val, val, val, false)
            }
        }
        (Some([ra, ga, ba]), None) => {
            // Only present in first PDF -> soft red wash preserving ink silhouette.
            let gray = luma(ra, ga, ba);
            if gray < 210 {
                (220, 38, 38, true)
            } else {
                (254, 226, 226, true)
            }
        }
        (None, Some([rb, gb, bb])) => {
            // Only present in second PDF -> soft blue wash preserving ink silhouette.
            let gray = luma(rb, gb, bb);
            if gray < 210 {
                (37, 99, 235, true)
            } else {
                (219, 234, 254, true)
            }
        }
        (None, None) => (236, 238, 242, false),
    }
}

#[inline]
fn luma(r: u8, g: u8, b: u8) -> u8 {
    let val = (77_u16 * u16::from(r) + 150_u16 * u16::from(g) + 29_u16 * u16::from(b)) >> 8;
    u8::try_from(val.min(255)).unwrap_or(255)
}

#[allow(clippy::cast_precision_loss)]
fn percent_rounded(changed: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let raw = (changed as f64 / total as f64) * 100.0;
    (raw * 1000.0).round() / 1000.0
}
