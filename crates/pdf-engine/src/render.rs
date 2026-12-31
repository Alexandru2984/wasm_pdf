use std::sync::Arc;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::{TRANSPARENT, WHITE};
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use serde::{Deserialize, Serialize};

use crate::page_tree::selected_pages;
use crate::{Error, MAX_INPUT_BYTES, PageRange, Result, validate_input_size};

/// Maximum number of pages rasterized in a single call to bound browser memory.
pub const MAX_RENDER_PAGES: usize = 64;

const MIN_DPI: f32 = 18.0;
const MAX_DPI: f32 = 300.0;
const DEFAULT_DPI: f32 = 144.0;
const MAX_EDGE_PX: u32 = 4096;
const MAX_TOTAL_PIXELS: usize = 64_000_000;

/// Options controlling pure-Rust PDF page rasterization via `hayro`.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct RenderOptions {
    /// Target resolution in DPI (`72.0` = 1x PDF points, `144.0` = 2x).
    #[serde(default = "default_dpi")]
    pub dpi: f32,
    /// Optional cap on the longest output edge in pixels (ideal for thumbnails/previews).
    #[serde(default)]
    pub max_dimension_px: Option<u32>,
    /// Render with a transparent background instead of opaque white paper.
    #[serde(default)]
    pub transparent_background: bool,
}

const fn default_dpi() -> f32 {
    DEFAULT_DPI
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            dpi: DEFAULT_DPI,
            max_dimension_px: None,
            transparent_background: false,
        }
    }
}

/// Single rasterized PDF page encoded as PNG.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RenderedPage {
    pub page_number: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

/// Render selected PDF pages to PNG images in pure Rust (CPU, zero native deps).
///
/// An empty `ranges` slice renders all pages up to [`MAX_RENDER_PAGES`].
///
/// # Errors
///
/// Returns an error for invalid DPI/bounds, oversized or encrypted PDFs,
/// invalid page ranges, or when more than [`MAX_RENDER_PAGES`] pages are
/// requested in one call.
pub fn render_pages(
    document: &[u8],
    ranges: &[PageRange],
    options: &RenderOptions,
) -> Result<Vec<RenderedPage>> {
    validate_input_size([document])?;
    validate_options(options)?;

    let pdf = Pdf::new(Arc::new(document.to_vec())).map_err(|error| match error {
        LoadPdfError::Decryption(_) => Error::EncryptedPdf { input_index: 0 },
        LoadPdfError::Invalid => Error::InvalidPdf {
            input_index: 0,
            reason: "could not parse PDF for rendering".to_owned(),
        },
    })?;

    let pages = pdf.pages();
    if pages.is_empty() {
        return Err(Error::EmptyPdf { input_index: 0 });
    }
    let page_count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let selected = selected_pages(ranges, page_count)?;
    if selected.len() > MAX_RENDER_PAGES {
        return Err(Error::RenderFailed {
            reason: format!(
                "rendering is limited to {MAX_RENDER_PAGES} pages per request (requested {})",
                selected.len()
            ),
        });
    }

    let cache = RenderCache::new();
    let interpreter_settings = InterpreterSettings::default();
    let render_settings = RenderSettings::default();
    let bg_color = if options.transparent_background {
        TRANSPARENT
    } else {
        WHITE
    };

    let mut rendered = Vec::with_capacity(selected.len());
    let mut total_pixels = 0_usize;
    let mut total_bytes = 0_usize;

    for page_number in selected {
        let index = usize::try_from(page_number - 1).map_err(|_| Error::InvalidPage {
            page_number,
            reason: "page number exceeds addressable index".to_owned(),
        })?;
        let page = pages.get(index).ok_or_else(|| Error::InvalidPage {
            page_number,
            reason: "page index missing in parsed PDF".to_owned(),
        })?;

        let scale = compute_scale(page.render_dimensions(), options)?;
        let pixmap = hayro::render(
            page,
            &cache,
            &interpreter_settings,
            &render_settings,
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color,
            },
        );
        let width = u32::from(pixmap.width());
        let height = u32::from(pixmap.height());
        if width == 0 || height == 0 {
            return Err(Error::RenderFailed {
                reason: format!("page {page_number} produced an empty image"),
            });
        }

        total_pixels =
            total_pixels.saturating_add((width as usize).saturating_mul(height as usize));
        if total_pixels > MAX_TOTAL_PIXELS {
            return Err(Error::RenderFailed {
                reason: format!(
                    "rendered output exceeded the {MAX_TOTAL_PIXELS} pixel memory budget; lower DPI or render fewer pages"
                ),
            });
        }

        let png = pixmap.into_png().map_err(|error| Error::RenderFailed {
            reason: format!("PNG encoding failed on page {page_number}: {error}"),
        })?;
        total_bytes = total_bytes.saturating_add(png.len());
        if total_bytes > MAX_INPUT_BYTES {
            return Err(Error::InputTooLarge {
                max_bytes: MAX_INPUT_BYTES,
            });
        }

        rendered.push(RenderedPage {
            page_number,
            name: format!("page-{page_number}.png"),
            width,
            height,
            bytes: png,
        });
    }

    Ok(rendered)
}

fn validate_options(options: &RenderOptions) -> Result<()> {
    if !options.dpi.is_finite() || !(MIN_DPI..=MAX_DPI).contains(&options.dpi) {
        return Err(Error::RenderFailed {
            reason: format!("DPI must be between {MIN_DPI} and {MAX_DPI}"),
        });
    }
    if let Some(max_dim) = options.max_dimension_px
        && !(32..=MAX_EDGE_PX).contains(&max_dim)
    {
        return Err(Error::RenderFailed {
            reason: format!("max_dimension_px must be between 32 and {MAX_EDGE_PX}"),
        });
    }
    Ok(())
}

#[allow(clippy::cast_precision_loss)]
fn compute_scale((raw_w, raw_h): (f32, f32), options: &RenderOptions) -> Result<f32> {
    if !raw_w.is_finite() || !raw_h.is_finite() || raw_w <= 0.0 || raw_h <= 0.0 {
        return Err(Error::RenderFailed {
            reason: "page has invalid dimensions".to_owned(),
        });
    }
    let scale = options.dpi / 72.0;
    let longest = raw_w.max(raw_h);
    let cap = options
        .max_dimension_px
        .map_or(MAX_EDGE_PX, |limit| limit.min(MAX_EDGE_PX)) as f32;
    let max_scale = cap / longest;
    let min_scale = 1.0 / raw_w.min(raw_h);
    // Keep at least one pixel on each axis without exceeding the pixel cap.
    if min_scale > max_scale {
        return Err(Error::RenderFailed {
            reason: "page aspect ratio exceeds the raster dimension limit".to_owned(),
        });
    }
    Ok(scale.min(max_scale).max(min_scale))
}
