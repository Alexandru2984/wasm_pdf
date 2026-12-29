use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, Stream, dictionary};
use serde::{Deserialize, Serialize};

use crate::{Error, Result, save_document, validate_input_size};

/// Maximum number of images converted in a single operation.
pub const MAX_IMAGES: usize = 128;

/// Maximum pixel count allowed for a decoded PNG image to guard browser RAM.
const MAX_PNG_PIXELS: u64 = 64_000_000;

const A4_WIDTH_PT: f32 = 595.28;
const A4_HEIGHT_PT: f32 = 841.89;
const LETTER_WIDTH_PT: f32 = 612.0;
const LETTER_HEIGHT_PT: f32 = 792.0;
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Target page sizing strategy for [`images_to_pdf`].
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImagePageSize {
    /// Fit each image on A4 (portrait or landscape matching image orientation).
    #[default]
    FitA4,
    /// Fit each image on US Letter (portrait or landscape matching orientation).
    FitLetter,
    /// Size each page directly to the image pixel dimensions (1 px = 1 pt).
    Original,
}

/// Configuration for converting JPEG/PNG images into a multi-page PDF.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct ImagesToPdfOptions {
    #[serde(default)]
    pub page_size: ImagePageSize,
    #[serde(default = "default_margin_pt")]
    pub margin_pt: f32,
}

const fn default_margin_pt() -> f32 {
    24.0
}

impl Default for ImagesToPdfOptions {
    fn default() -> Self {
        Self {
            page_size: ImagePageSize::FitA4,
            margin_pt: default_margin_pt(),
        }
    }
}

/// Convert JPEG and PNG images into a single multi-page PDF locally in memory.
///
/// JPEG streams are embedded losslessly via `/DCTDecode` without re-encoding.
/// PNG images (8-bit Grayscale, RGB, Indexed Palette, Grayscale+Alpha, RGBA)
/// are decoded in safe Rust, preserving alpha channels as PDF `/SMask` streams.
///
/// # Errors
///
/// Returns an error for empty/oversized inputs, unsupported or malformed image
/// data, invalid margins, or serialization failures.
pub fn images_to_pdf(images: &[Vec<u8>], options: &ImagesToPdfOptions) -> Result<Vec<u8>> {
    if images.is_empty() {
        return Err(Error::NoImages);
    }
    if images.len() > MAX_IMAGES {
        return Err(Error::TooManyImages { max: MAX_IMAGES });
    }
    if !options.margin_pt.is_finite() || !(0.0..=200.0).contains(&options.margin_pt) {
        return Err(Error::InvalidImage {
            input_index: 0,
            reason: "margin_pt must be between 0 and 200 points".to_owned(),
        });
    }
    validate_input_size(images.iter().map(Vec::as_slice))?;

    let mut document = Document::with_version("1.7");
    let page_tree_id = document.new_object_id();
    let mut page_ids = Vec::with_capacity(images.len());

    for (input_index, raw) in images.iter().enumerate() {
        let decoded = decode_image(raw, input_index)?;
        let (width, height) = (decoded.width, decoded.height);
        let image_id = embed_image(&mut document, decoded, input_index)?;
        let (page_w, page_h, draw_x, draw_y, draw_w, draw_h) =
            compute_layout(width, height, *options);

        let content = Content {
            operations: vec![
                Operation::new("q", vec![]),
                Operation::new(
                    "cm",
                    vec![
                        draw_w.into(),
                        0.into(),
                        0.into(),
                        draw_h.into(),
                        draw_x.into(),
                        draw_y.into(),
                    ],
                ),
                Operation::new("Do", vec![Object::Name(b"Im1".to_vec())]),
                Operation::new("Q", vec![]),
            ],
        }
        .encode()
        .map_err(|error| Error::WriteFailed(format!("could not encode image page: {error}")))?;

        let content_id = document.add_object(Stream::new(dictionary! {}, content));
        let resources_id = document.add_object(dictionary! {
            "XObject" => dictionary! { "Im1" => image_id },
        });
        let page_id = document.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => page_tree_id,
            "MediaBox" => vec![0.into(), 0.into(), page_w.into(), page_h.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        page_ids.push(page_id);
    }

    let page_count = u32::try_from(page_ids.len())
        .map_err(|_| Error::WriteFailed("page count exceeds PDF integer limit".to_owned()))?;
    document.objects.insert(
        page_tree_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => page_ids.into_iter().map(Object::Reference).collect::<Vec<_>>(),
            "Count" => page_count,
        }),
    );
    let catalog_id = document.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => page_tree_id,
    });
    document.trailer.set("Root", catalog_id);
    save_document(&mut document)
}

#[derive(Clone, Copy)]
enum ColorSpace {
    Gray,
    Rgb,
    Cmyk,
}

impl ColorSpace {
    const fn pdf_name(self) -> &'static str {
        match self {
            Self::Gray => "DeviceGray",
            Self::Rgb => "DeviceRGB",
            Self::Cmyk => "DeviceCMYK",
        }
    }
}

enum ImagePayload<'a> {
    Jpeg(&'a [u8]),
    FlateRaw {
        color_bytes: Vec<u8>,
        alpha_bytes: Option<Vec<u8>>,
    },
}

struct DecodedImage<'a> {
    width: u32,
    height: u32,
    bits_per_component: u8,
    color_space: ColorSpace,
    payload: ImagePayload<'a>,
}

fn decode_image(bytes: &[u8], input_index: usize) -> Result<DecodedImage<'_>> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        decode_jpeg(bytes, input_index)
    } else if bytes.starts_with(&PNG_SIGNATURE) {
        decode_png(bytes, input_index)
    } else {
        Err(Error::InvalidImage {
            input_index,
            reason: "unsupported format; provide JPEG (.jpg) or PNG (.png) images".to_owned(),
        })
    }
}

fn embed_image(
    document: &mut Document,
    image: DecodedImage<'_>,
    input_index: usize,
) -> Result<lopdf::ObjectId> {
    let width = i64::from(image.width);
    let height = i64::from(image.height);
    let bpc = i64::from(image.bits_per_component);

    match image.payload {
        ImagePayload::Jpeg(raw_jpeg) => Ok(document.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => width,
                "Height" => height,
                "ColorSpace" => image.color_space.pdf_name(),
                "BitsPerComponent" => bpc,
                "Filter" => "DCTDecode",
            },
            raw_jpeg.to_vec(),
        ))),
        ImagePayload::FlateRaw {
            color_bytes,
            alpha_bytes,
        } => {
            let smask_id = if let Some(alpha) = alpha_bytes {
                let compressed_alpha = flate_bytes(&alpha, input_index)?;
                Some(document.add_object(Stream::new(
                    dictionary! {
                        "Type" => "XObject",
                        "Subtype" => "Image",
                        "Width" => width,
                        "Height" => height,
                        "ColorSpace" => "DeviceGray",
                        "BitsPerComponent" => 8,
                        "Filter" => "FlateDecode",
                    },
                    compressed_alpha,
                )))
            } else {
                None
            };

            let compressed_color = flate_bytes(&color_bytes, input_index)?;
            let mut dict = dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => width,
                "Height" => height,
                "ColorSpace" => image.color_space.pdf_name(),
                "BitsPerComponent" => bpc,
                "Filter" => "FlateDecode",
            };
            if let Some(smask_id) = smask_id {
                dict.set("SMask", smask_id);
            }
            Ok(document.add_object(Stream::new(dict, compressed_color)))
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn compute_layout(
    width: u32,
    height: u32,
    options: ImagesToPdfOptions,
) -> (f32, f32, f32, f32, f32, f32) {
    let img_w = width as f32;
    let img_h = height as f32;

    let (base_w, base_h) = match options.page_size {
        ImagePageSize::Original => return (img_w, img_h, 0.0, 0.0, img_w, img_h),
        ImagePageSize::FitA4 => (A4_WIDTH_PT, A4_HEIGHT_PT),
        ImagePageSize::FitLetter => (LETTER_WIDTH_PT, LETTER_HEIGHT_PT),
    };

    let (page_w, page_h) = if img_w > img_h {
        (base_h, base_w)
    } else {
        (base_w, base_h)
    };
    let margin = options.margin_pt.min(page_w * 0.4).min(page_h * 0.4);
    let avail_w = (page_w - 2.0 * margin).max(1.0);
    let avail_h = (page_h - 2.0 * margin).max(1.0);
    let scale = (avail_w / img_w).min(avail_h / img_h);
    let draw_w = img_w * scale;
    let draw_h = img_h * scale;
    let draw_x = (page_w - draw_w) * 0.5;
    let draw_y = (page_h - draw_h) * 0.5;
    (page_w, page_h, draw_x, draw_y, draw_w, draw_h)
}

fn decode_jpeg(bytes: &[u8], input_index: usize) -> Result<DecodedImage<'_>> {
    let mut pos = 2_usize;
    while pos + 1 < bytes.len() {
        while pos < bytes.len() && bytes[pos] != 0xFF {
            pos += 1;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;

        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if matches!(marker, 0xD0..=0xD8 | 0x01) {
            continue;
        }
        if pos + 2 > bytes.len() {
            break;
        }
        let segment_len = usize::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
        if segment_len < 2 || pos + segment_len > bytes.len() {
            return Err(Error::InvalidImage {
                input_index,
                reason: "JPEG segment length is out of bounds".to_owned(),
            });
        }

        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if segment_len < 8 {
                return Err(Error::InvalidImage {
                    input_index,
                    reason: "JPEG SOF header is truncated".to_owned(),
                });
            }
            let precision = bytes[pos + 2];
            let height = u32::from(u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]));
            let width = u32::from(u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]));
            let components = bytes[pos + 7];
            if width == 0 || height == 0 {
                return Err(Error::InvalidImage {
                    input_index,
                    reason: "JPEG dimensions must be non-zero".to_owned(),
                });
            }
            let color_space = match components {
                1 => ColorSpace::Gray,
                3 => ColorSpace::Rgb,
                4 => ColorSpace::Cmyk,
                _ => {
                    return Err(Error::InvalidImage {
                        input_index,
                        reason: format!("unsupported JPEG component count: {components}"),
                    });
                }
            };
            return Ok(DecodedImage {
                width,
                height,
                bits_per_component: precision,
                color_space,
                payload: ImagePayload::Jpeg(bytes),
            });
        }

        pos += segment_len;
    }

    Err(Error::InvalidImage {
        input_index,
        reason: "JPEG frame header (SOF) not found".to_owned(),
    })
}

struct PngHeader {
    width: u32,
    height: u32,
    color_type: u8,
}

fn parse_png_ihdr(chunk_data: &[u8], input_index: usize) -> Result<PngHeader> {
    if chunk_data.len() != 13 {
        return Err(png_error(input_index, "invalid IHDR chunk length"));
    }
    let width = u32::from_be_bytes([chunk_data[0], chunk_data[1], chunk_data[2], chunk_data[3]]);
    let height = u32::from_be_bytes([chunk_data[4], chunk_data[5], chunk_data[6], chunk_data[7]]);
    let bit_depth = chunk_data[8];
    let color_type = chunk_data[9];
    if width == 0 || height == 0 {
        return Err(png_error(input_index, "PNG dimensions must be non-zero"));
    }
    if u64::from(width).saturating_mul(u64::from(height)) > MAX_PNG_PIXELS {
        return Err(png_error(
            input_index,
            "PNG image exceeds the 64 megapixel safety limit",
        ));
    }
    if chunk_data[10] != 0 || chunk_data[11] != 0 {
        return Err(png_error(input_index, "unsupported PNG compression/filter"));
    }
    if chunk_data[12] != 0 {
        return Err(png_error(
            input_index,
            "interlaced (Adam7) PNG is not supported yet",
        ));
    }
    if bit_depth != 8 {
        return Err(png_error(
            input_index,
            &format!("only 8-bit PNG images are supported (got {bit_depth}-bit)"),
        ));
    }
    Ok(PngHeader {
        width,
        height,
        color_type,
    })
}

fn decode_png(bytes: &[u8], input_index: usize) -> Result<DecodedImage<'_>> {
    let mut pos = PNG_SIGNATURE.len();
    let mut header: Option<PngHeader> = None;
    let mut palette: Option<&[u8]> = None;
    let mut trns: Option<&[u8]> = None;
    let mut idat = Vec::new();

    while pos + 12 <= bytes.len() {
        let chunk_len =
            u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(chunk_len)
            .ok_or_else(|| png_error(input_index, "PNG chunk length overflow"))?;
        if data_end + 4 > bytes.len() {
            return Err(png_error(input_index, "PNG chunk truncated"));
        }
        let chunk_data = &bytes[data_start..data_end];

        match chunk_type {
            b"IHDR" => header = Some(parse_png_ihdr(chunk_data, input_index)?),
            b"PLTE" => palette = Some(chunk_data),
            b"tRNS" => trns = Some(chunk_data),
            b"IDAT" => idat.extend_from_slice(chunk_data),
            b"IEND" => break,
            _ => {}
        }
        pos = data_end + 4;
    }

    let Some(PngHeader {
        width,
        height,
        color_type,
    }) = header
    else {
        return Err(png_error(input_index, "missing PNG IHDR chunk"));
    };
    if idat.is_empty() {
        return Err(png_error(input_index, "missing PNG IDAT data"));
    }

    let bpp: usize = match color_type {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => {
            return Err(png_error(
                input_index,
                &format!("unsupported PNG color type {color_type}"),
            ));
        }
    };
    let row_bytes = (width as usize)
        .checked_mul(bpp)
        .ok_or_else(|| png_error(input_index, "PNG row stride overflow"))?;
    let expected_raw_len = (height as usize)
        .checked_mul(row_bytes + 1)
        .ok_or_else(|| png_error(input_index, "PNG buffer size overflow"))?;

    let mut decompressed = Vec::with_capacity(expected_raw_len.min(4 * 1024 * 1024));
    let limit = u64::try_from(expected_raw_len)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    ZlibDecoder::new(idat.as_slice())
        .take(limit)
        .read_to_end(&mut decompressed)
        .map_err(|error| png_error(input_index, &format!("PNG decompression failed: {error}")))?;
    if decompressed.len() != expected_raw_len {
        return Err(png_error(
            input_index,
            "PNG decompressed scanline length does not match IHDR dimensions",
        ));
    }

    let unfiltered =
        unfilter_png_rows(&decompressed, height as usize, row_bytes, bpp, input_index)?;
    let (color_space, color_bytes, alpha_bytes) =
        split_png_channels(&unfiltered, color_type, palette, trns, input_index)?;

    Ok(DecodedImage {
        width,
        height,
        bits_per_component: 8,
        color_space,
        payload: ImagePayload::FlateRaw {
            color_bytes,
            alpha_bytes,
        },
    })
}

fn unfilter_png_rows(
    raw: &[u8],
    height: usize,
    row_bytes: usize,
    bpp: usize,
    input_index: usize,
) -> Result<Vec<u8>> {
    let mut output = vec![0_u8; height * row_bytes];
    let stride = row_bytes + 1;

    for row in 0..height {
        let filter_type = raw[row * stride];
        let src = &raw[row * stride + 1..row * stride + 1 + row_bytes];
        let dst_start = row * row_bytes;

        for col in 0..row_bytes {
            let left = if col >= bpp {
                output[dst_start + col - bpp]
            } else {
                0
            };
            let up = if row > 0 {
                output[dst_start - row_bytes + col]
            } else {
                0
            };
            let up_left = if row > 0 && col >= bpp {
                output[dst_start - row_bytes + col - bpp]
            } else {
                0
            };
            let recon = match filter_type {
                0 => src[col],
                1 => src[col].wrapping_add(left),
                2 => src[col].wrapping_add(up),
                3 => src[col].wrapping_add(u8::midpoint(left, up)),
                4 => src[col].wrapping_add(paeth_predictor(left, up, up_left)),
                _ => {
                    return Err(png_error(
                        input_index,
                        &format!("unknown PNG scanline filter {filter_type}"),
                    ));
                }
            };
            output[dst_start + col] = recon;
        }
    }

    Ok(output)
}

fn paeth_predictor(left: u8, up: u8, up_left: u8) -> u8 {
    let a = i32::from(left);
    let b = i32::from(up);
    let c = i32::from(up_left);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        left
    } else if pb <= pc {
        up
    } else {
        up_left
    }
}

fn split_png_channels(
    pixels: &[u8],
    color_type: u8,
    palette: Option<&[u8]>,
    trns: Option<&[u8]>,
    input_index: usize,
) -> Result<(ColorSpace, Vec<u8>, Option<Vec<u8>>)> {
    match color_type {
        0 => Ok((ColorSpace::Gray, pixels.to_vec(), None)),
        2 => Ok((ColorSpace::Rgb, pixels.to_vec(), None)),
        3 => {
            let plte = palette.ok_or_else(|| png_error(input_index, "indexed PNG missing PLTE"))?;
            if !plte.len().is_multiple_of(3) {
                return Err(png_error(input_index, "invalid PLTE palette length"));
            }
            let entries = plte.len() / 3;
            let has_alpha = trns.is_some_and(|table| table.iter().any(|&alpha| alpha < 255));
            let mut rgb = Vec::with_capacity(pixels.len() * 3);
            let mut alpha = has_alpha.then(|| Vec::with_capacity(pixels.len()));
            for &index in pixels {
                let idx = usize::from(index);
                if idx >= entries {
                    return Err(png_error(input_index, "PNG palette index out of range"));
                }
                rgb.extend_from_slice(&plte[idx * 3..idx * 3 + 3]);
                if let Some(ref mut alpha_buf) = alpha {
                    let value = trns
                        .and_then(|table| table.get(idx).copied())
                        .unwrap_or(255);
                    alpha_buf.push(value);
                }
            }
            Ok((ColorSpace::Rgb, rgb, alpha))
        }
        4 => {
            let count = pixels.len() / 2;
            let mut gray = Vec::with_capacity(count);
            let mut alpha = Vec::with_capacity(count);
            let mut has_transparency = false;
            for pair in pixels.chunks_exact(2) {
                gray.push(pair[0]);
                alpha.push(pair[1]);
                if pair[1] < 255 {
                    has_transparency = true;
                }
            }
            Ok((ColorSpace::Gray, gray, has_transparency.then_some(alpha)))
        }
        6 => {
            let count = pixels.len() / 4;
            let mut rgb = Vec::with_capacity(count * 3);
            let mut alpha = Vec::with_capacity(count);
            let mut has_transparency = false;
            for quad in pixels.chunks_exact(4) {
                rgb.extend_from_slice(&quad[..3]);
                alpha.push(quad[3]);
                if quad[3] < 255 {
                    has_transparency = true;
                }
            }
            Ok((ColorSpace::Rgb, rgb, has_transparency.then_some(alpha)))
        }
        _ => Err(png_error(input_index, "unsupported PNG color type")),
    }
}

fn flate_bytes(bytes: &[u8], input_index: usize) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(bytes)
        .map_err(|error| png_error(input_index, &format!("Flate encoding failed: {error}")))?;
    encoder
        .finish()
        .map_err(|error| png_error(input_index, &format!("Flate finish failed: {error}")))
}

fn png_error(input_index: usize, reason: &str) -> Error {
    Error::InvalidImage {
        input_index,
        reason: reason.to_owned(),
    }
}
