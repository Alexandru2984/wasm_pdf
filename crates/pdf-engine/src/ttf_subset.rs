//! Pure-Rust TrueType parser, zero-remapping `glyf`/`loca` subsetter, and
//! PDF `Type0`/`CIDFontType2` + `ToUnicode` writer for embedded Unicode text.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::sync::OnceLock;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use lopdf::{Document, Object, ObjectId, Stream, StringFormat, dictionary};

use crate::{Error, Result};

const EMBEDDED_FONT_ZLIB: &[u8] = include_bytes!("../assets/dejavu-sans-subset.ttf.zlib");
const BASE_FONT_NAME: &str = "DejaVuSans";

static FONT_DATA: OnceLock<Vec<u8>> = OnceLock::new();

/// Prepared embedded Unicode font bound to a specific output PDF document.
pub(crate) struct EmbeddedUnicodeFont {
    pub font_id: ObjectId,
    glyph_map: BTreeMap<char, u16>,
    widths_1000: BTreeMap<u16, u16>,
}

impl EmbeddedUnicodeFont {
    /// Encode `text` into big-endian 16-bit glyph IDs for `Identity-H` `Tj`.
    pub(crate) fn encode_text(&self, text: &str) -> Object {
        let mut bytes = Vec::with_capacity(text.chars().count() * 2);
        for character in text.chars() {
            let gid = self.glyph_map.get(&character).copied().unwrap_or(0);
            bytes.extend_from_slice(&gid.to_be_bytes());
        }
        Object::String(bytes, StringFormat::Hexadecimal)
    }

    /// Measure `text` advance width in PDF user-space points at `font_size`.
    pub(crate) fn measure_width(&self, text: &str, font_size: f32) -> f32 {
        let total_units: u32 = text
            .chars()
            .map(|character| {
                let gid = self.glyph_map.get(&character).copied().unwrap_or(0);
                u32::from(self.widths_1000.get(&gid).copied().unwrap_or(600))
            })
            .sum();
        #[allow(clippy::cast_precision_loss)]
        {
            (total_units as f32 / 1000.0) * font_size
        }
    }
}

/// Validate that every character in `text` is printable and present in the
/// embedded Unicode TrueType font.
pub(crate) fn validate_unicode_text(text: &str) -> Result<()> {
    let parsed = TrueTypeFont::parse(embedded_ttf_bytes())?;
    for character in text.chars() {
        if character.is_control() {
            return Err(Error::InvalidWatermark {
                reason: "control characters are not allowed in PDF text".to_owned(),
            });
        }
        if parsed.glyph_id(character).is_none() {
            return Err(Error::InvalidWatermark {
                reason: format!(
                    "character '{character}' (U+{:04X}) is not supported by the embedded font",
                    u32::from(character)
                ),
            });
        }
    }
    Ok(())
}

/// Determine which input codepoints can be embedded in the bundled font.
pub(crate) fn supported_unicode_characters<'a>(
    texts: impl IntoIterator<Item = &'a str>,
) -> Result<BTreeSet<char>> {
    let parsed = TrueTypeFont::parse(embedded_ttf_bytes())?;
    Ok(texts
        .into_iter()
        .flat_map(str::chars)
        .filter(|character| !character.is_control() && parsed.glyph_id(*character).is_some())
        .collect())
}

/// Subset the embedded Unicode font to the characters used in `texts` and add
/// the resulting `Type0` / `CIDFontType2` / `ToUnicode` objects to `document`.
pub(crate) fn embed_subset_font<'a>(
    document: &mut Document,
    texts: impl IntoIterator<Item = &'a str>,
) -> Result<EmbeddedUnicodeFont> {
    let parsed = TrueTypeFont::parse(embedded_ttf_bytes())?;
    let mut glyph_map = BTreeMap::<char, u16>::new();
    let mut gid_to_char = BTreeMap::<u16, char>::new();
    let mut used_gids = BTreeSet::<u16>::new();
    used_gids.insert(0); // Always preserve .notdef

    for text in texts {
        for character in text.chars() {
            let gid = parsed
                .glyph_id(character)
                .ok_or_else(|| Error::InvalidWatermark {
                    reason: format!(
                        "character '{character}' (U+{:04X}) is not supported by the embedded font",
                        u32::from(character)
                    ),
                })?;
            glyph_map.insert(character, gid);
            gid_to_char.entry(gid).or_insert(character);
            used_gids.insert(gid);
        }
    }

    let subset_bytes = parsed.build_subset(&used_gids)?;
    let compressed = flate_compress(&subset_bytes)?;
    let font_file_id = document.add_object(Stream::new(
        dictionary! {
            "Length1" => i64::try_from(subset_bytes.len()).unwrap_or(i64::MAX),
            "Filter" => "FlateDecode",
        },
        compressed,
    ));

    let subset_name = format!("{}+{BASE_FONT_NAME}", subset_tag(&used_gids));
    let scale = |value: i16| -> i64 {
        let upem = i64::from(parsed.units_per_em.max(1));
        (i64::from(value) * 1000) / upem
    };
    let descriptor_id = document.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => subset_name.as_str(),
        "Flags" => 32,
        "FontBBox" => vec![
            scale(parsed.x_min).into(),
            scale(parsed.y_min).into(),
            scale(parsed.x_max).into(),
            scale(parsed.y_max).into(),
        ],
        "ItalicAngle" => 0,
        "Ascent" => scale(parsed.ascent),
        "Descent" => scale(parsed.descent),
        "CapHeight" => scale(parsed.ascent),
        "StemV" => 80,
        "FontFile2" => font_file_id,
    });

    let mut widths_1000 = BTreeMap::<u16, u16>::new();
    let mut width_array = Vec::with_capacity(used_gids.len() * 2);
    for &gid in &used_gids {
        let width = parsed.advance_width_1000(gid);
        widths_1000.insert(gid, width);
        width_array.push(Object::Integer(i64::from(gid)));
        width_array.push(Object::Array(vec![Object::Integer(i64::from(width))]));
    }

    let cid_font_id = document.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "CIDFontType2",
        "BaseFont" => subset_name.as_str(),
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0,
        },
        "FontDescriptor" => descriptor_id,
        "DW" => 1000,
        "W" => width_array,
        "CIDToGIDMap" => "Identity",
    });

    let cmap_bytes = build_tounicode_cmap(&gid_to_char);
    let cmap_compressed = flate_compress(&cmap_bytes)?;
    let to_unicode_id = document.add_object(Stream::new(
        dictionary! {
            "Filter" => "FlateDecode",
        },
        cmap_compressed,
    ));

    let font_id = document.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => subset_name.as_str(),
        "Encoding" => "Identity-H",
        "DescendantFonts" => vec![Object::Reference(cid_font_id)],
        "ToUnicode" => to_unicode_id,
    });

    Ok(EmbeddedUnicodeFont {
        font_id,
        glyph_map,
        widths_1000,
    })
}

/// Embed a WinAnsi-encoded TrueType subset (`FirstChar = 32`, `LastChar = 255`)
/// backed by the bundled `DejaVuSans` font. Used by PDF/A-2b conversion to
/// replace unembedded standard Base-14 Type1 fonts without rewriting content streams.
pub(crate) fn embed_winansi_truetype_dict(document: &mut Document) -> Result<lopdf::Dictionary> {
    let parsed = TrueTypeFont::parse(embedded_ttf_bytes())?;
    let mut used_gids = BTreeSet::<u16>::new();
    used_gids.insert(0);

    let mut widths = Vec::with_capacity(224);
    for code in 32_u8..=255_u8 {
        let ch = winansi_to_char(code);
        let gid = ch.and_then(|c| parsed.glyph_id(c)).unwrap_or(0);
        used_gids.insert(gid);
        widths.push(Object::Integer(i64::from(parsed.advance_width_1000(gid))));
    }

    let subset_bytes = parsed.build_subset(&used_gids)?;
    let compressed = flate_compress(&subset_bytes)?;
    let font_file_id = document.add_object(Stream::new(
        dictionary! {
            "Length1" => i64::try_from(subset_bytes.len()).unwrap_or(i64::MAX),
            "Filter" => "FlateDecode",
        },
        compressed,
    ));

    let subset_name = format!("{}+{BASE_FONT_NAME}", subset_tag(&used_gids));
    let scale = |value: i16| -> i64 {
        let upem = i64::from(parsed.units_per_em.max(1));
        (i64::from(value) * 1000) / upem
    };
    let descriptor_id = document.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => subset_name.as_str(),
        "Flags" => 32,
        "FontBBox" => vec![
            scale(parsed.x_min).into(),
            scale(parsed.y_min).into(),
            scale(parsed.x_max).into(),
            scale(parsed.y_max).into(),
        ],
        "ItalicAngle" => 0,
        "Ascent" => scale(parsed.ascent),
        "Descent" => scale(parsed.descent),
        "CapHeight" => scale(parsed.ascent),
        "StemV" => 80,
        "FontFile2" => font_file_id,
    });

    Ok(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => subset_name.as_str(),
        "FirstChar" => 32_i64,
        "LastChar" => 255_i64,
        "Widths" => widths,
        "FontDescriptor" => descriptor_id,
        "Encoding" => "WinAnsiEncoding",
    })
}

fn winansi_to_char(code: u8) -> Option<char> {
    match code {
        0x20..=0x7E | 0xA0..=0xFF => Some(char::from(code)),
        0x80 => Some('\u{20AC}'),
        0x82 => Some('\u{201A}'),
        0x83 => Some('\u{0192}'),
        0x84 => Some('\u{201E}'),
        0x85 => Some('\u{2026}'),
        0x86 => Some('\u{2020}'),
        0x87 => Some('\u{2021}'),
        0x88 => Some('\u{02C6}'),
        0x89 => Some('\u{2030}'),
        0x8A => Some('\u{0160}'),
        0x8B => Some('\u{2039}'),
        0x8C => Some('\u{0152}'),
        0x8E => Some('\u{017D}'),
        0x91 => Some('\u{2018}'),
        0x92 => Some('\u{2019}'),
        0x93 => Some('\u{201C}'),
        0x94 => Some('\u{201D}'),
        0x95 => Some('\u{2022}'),
        0x96 => Some('\u{2013}'),
        0x97 => Some('\u{2014}'),
        0x98 => Some('\u{02DC}'),
        0x99 => Some('\u{2122}'),
        0x9A => Some('\u{0161}'),
        0x9B => Some('\u{203A}'),
        0x9C => Some('\u{0153}'),
        0x9E => Some('\u{017E}'),
        0x9F => Some('\u{0178}'),
        _ => None,
    }
}

fn embedded_ttf_bytes() -> &'static [u8] {
    FONT_DATA.get_or_init(|| {
        let mut decoder = ZlibDecoder::new(EMBEDDED_FONT_ZLIB);
        let mut raw = Vec::with_capacity(65_536);
        let _ = decoder.read_to_end(&mut raw);
        raw
    })
}

fn flate_compress(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(bytes)
        .map_err(|error| Error::WriteFailed(format!("zlib compression failed: {error}")))?;
    encoder
        .finish()
        .map_err(|error| Error::WriteFailed(format!("zlib finish failed: {error}")))
}

fn subset_tag(used_gids: &BTreeSet<u16>) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &gid in used_gids {
        hash ^= u64::from(gid);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let mut tag = String::with_capacity(6);
    for shift in 0..6 {
        let letter_index = ((hash >> (shift * 5)) % 26) as u8;
        tag.push(char::from(b'A' + letter_index));
    }
    tag
}

fn build_tounicode_cmap(gid_to_char: &BTreeMap<u16, char>) -> Vec<u8> {
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n\
         <0000> <FFFF>\n\
         endcodespacerange\n",
    );

    let entries = gid_to_char.iter().collect::<Vec<_>>();
    for chunk in entries.chunks(100) {
        let _ = writeln!(out, "{} beginbfchar", chunk.len());
        for &(&gid, &character) in chunk {
            let mut utf16 = [0_u16; 2];
            let encoded = character.encode_utf16(&mut utf16);
            let _ = write!(out, "<{gid:04X}> <");
            for unit in encoded {
                let _ = write!(out, "{unit:04X}");
            }
            out.push_str(">\n");
        }
        out.push_str("endbfchar\n");
    }

    out.push_str(
        "endcmap\n\
         CMapName currentdict /CMap defineresource pop\n\
         end\n\
         end\n",
    );
    out.into_bytes()
}

struct TrueTypeFont<'a> {
    tables: BTreeMap<[u8; 4], &'a [u8]>,
    units_per_em: u16,
    x_min: i16,
    y_min: i16,
    x_max: i16,
    y_max: i16,
    index_to_loc_format: i16,
    ascent: i16,
    descent: i16,
    number_of_hmetrics: u16,
    num_glyphs: u16,
    cmap_subtable: &'a [u8],
}

impl<'a> TrueTypeFont<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        if data.len() < 12 {
            return Err(font_error("embedded font header is truncated"));
        }
        let num_tables = usize::from(read_u16(data, 4)?);
        let directory_end = 12_usize
            .checked_add(num_tables.saturating_mul(16))
            .ok_or_else(|| font_error("table directory overflow"))?;
        if data.len() < directory_end {
            return Err(font_error("embedded font table directory is truncated"));
        }

        let mut tables = BTreeMap::new();
        for index in 0..num_tables {
            let entry = 12 + index * 16;
            let tag: [u8; 4] = data[entry..entry + 4]
                .try_into()
                .map_err(|_| font_error("invalid table tag"))?;
            let offset = read_u32(data, entry + 8)? as usize;
            let length = read_u32(data, entry + 12)? as usize;
            let end = offset
                .checked_add(length)
                .ok_or_else(|| font_error("table range overflow"))?;
            if end > data.len() {
                return Err(font_error("table extends past end of font"));
            }
            tables.insert(tag, &data[offset..end]);
        }

        let head = table(&tables, *b"head")?;
        if head.len() < 54 {
            return Err(font_error("head table is truncated"));
        }
        let hhea = table(&tables, *b"hhea")?;
        if hhea.len() < 36 {
            return Err(font_error("hhea table is truncated"));
        }
        let maxp = table(&tables, *b"maxp")?;
        if maxp.len() < 6 {
            return Err(font_error("maxp table is truncated"));
        }
        let cmap = table(&tables, *b"cmap")?;
        let cmap_subtable = find_cmap_format4(cmap)?;

        Ok(Self {
            tables,
            units_per_em: read_u16(head, 18)?,
            x_min: read_i16(head, 36)?,
            y_min: read_i16(head, 38)?,
            x_max: read_i16(head, 40)?,
            y_max: read_i16(head, 42)?,
            index_to_loc_format: read_i16(head, 50)?,
            ascent: read_i16(hhea, 4)?,
            descent: read_i16(hhea, 6)?,
            number_of_hmetrics: read_u16(hhea, 34)?,
            num_glyphs: read_u16(maxp, 4)?,
            cmap_subtable,
        })
    }

    fn glyph_id(&self, character: char) -> Option<u16> {
        let codepoint = u16::try_from(u32::from(character)).ok()?;
        let sub = self.cmap_subtable;
        let seg_count_x2 = usize::from(read_u16(sub, 6).ok()?);
        let seg_count = seg_count_x2 / 2;
        let end_code_offset = 14;
        let start_code_offset = end_code_offset + seg_count_x2 + 2;
        let id_delta_offset = start_code_offset + seg_count_x2;
        let id_range_offset = id_delta_offset + seg_count_x2;

        for segment in 0..seg_count {
            let end_code = read_u16(sub, end_code_offset + segment * 2).ok()?;
            if codepoint > end_code {
                continue;
            }
            let start_code = read_u16(sub, start_code_offset + segment * 2).ok()?;
            if codepoint < start_code {
                return None;
            }
            let delta = read_i16(sub, id_delta_offset + segment * 2).ok()?;
            let range_pos = id_range_offset + segment * 2;
            let range_offset = usize::from(read_u16(sub, range_pos).ok()?);
            let gid = if range_offset == 0 {
                codepoint.wrapping_add_signed(delta)
            } else {
                let glyph_pos = range_pos
                    .checked_add(range_offset)?
                    .checked_add(usize::from(codepoint - start_code) * 2)?;
                let raw = read_u16(sub, glyph_pos).ok()?;
                if raw == 0 {
                    return None;
                }
                raw.wrapping_add_signed(delta)
            };
            return (gid != 0 && gid < self.num_glyphs).then_some(gid);
        }
        None
    }

    fn advance_width_1000(&self, gid: u16) -> u16 {
        let Ok(hmtx) = table(&self.tables, *b"hmtx") else {
            return 600;
        };
        let metric_count = usize::from(self.number_of_hmetrics);
        if metric_count == 0 {
            return 600;
        }
        let metric_index = usize::from(gid).min(metric_count - 1);
        let raw_advance = read_u16(hmtx, metric_index * 4).unwrap_or(self.units_per_em / 2);
        let upem = u32::from(self.units_per_em.max(1));
        let scaled = (u32::from(raw_advance) * 1000 + upem / 2) / upem;
        u16::try_from(scaled).unwrap_or(1000)
    }

    /// Build a valid subsetted TrueType font keeping only `used_gids` (plus
    /// recursively any composite glyph components) in their original GID slots.
    fn build_subset(&self, used_gids: &BTreeSet<u16>) -> Result<Vec<u8>> {
        let glyf = table(&self.tables, *b"glyf")?;
        let loca = table(&self.tables, *b"loca")?;
        let offsets = self.parse_loca_offsets(loca, glyf.len())?;

        // Close over composite glyphs so accented glyphs keep all base/diacritic parts.
        let mut kept = BTreeSet::<u16>::new();
        let mut queue = VecDeque::<u16>::new();
        for &gid in used_gids {
            if usize::from(gid) < usize::from(self.num_glyphs) && kept.insert(gid) {
                queue.push_back(gid);
            }
        }
        while let Some(gid) = queue.pop_front() {
            let idx = usize::from(gid);
            let slice = &glyf[offsets[idx]..offsets[idx + 1]];
            for component_gid in composite_components(slice)? {
                if usize::from(component_gid) < usize::from(self.num_glyphs)
                    && kept.insert(component_gid)
                {
                    queue.push_back(component_gid);
                }
            }
        }

        // Rebuild glyf + format-1 (32-bit) loca tables preserving original GIDs.
        let mut new_glyf = Vec::new();
        let mut new_loca = Vec::with_capacity((usize::from(self.num_glyphs) + 1) * 4);
        for gid in 0..usize::from(self.num_glyphs) {
            let offset_u32 = u32::try_from(new_glyf.len())
                .map_err(|_| font_error("subset glyf table exceeded 4 GiB"))?;
            new_loca.extend_from_slice(&offset_u32.to_be_bytes());
            if let Ok(gid_u16) = u16::try_from(gid)
                && kept.contains(&gid_u16)
            {
                let slice = &glyf[offsets[gid]..offsets[gid + 1]];
                new_glyf.extend_from_slice(slice);
                while !new_glyf.len().is_multiple_of(4) {
                    new_glyf.push(0);
                }
            }
        }
        let end_u32 = u32::try_from(new_glyf.len())
            .map_err(|_| font_error("subset glyf table exceeded 4 GiB"))?;
        new_loca.extend_from_slice(&end_u32.to_be_bytes());

        // Copy head with indexToLocFormat = 1 (long 32-bit loca) and zero checkSumAdjustment.
        let mut new_head = table(&self.tables, *b"head")?.to_vec();
        new_head[8..12].copy_from_slice(&0_u32.to_be_bytes());
        new_head[50..52].copy_from_slice(&1_i16.to_be_bytes());

        let mut out_tables = BTreeMap::<[u8; 4], Vec<u8>>::new();
        for (&tag, &bytes) in &self.tables {
            if tag == *b"glyf" || tag == *b"loca" || tag == *b"head" {
                continue;
            }
            out_tables.insert(tag, bytes.to_vec());
        }
        out_tables.insert(*b"head", new_head);
        out_tables.insert(*b"loca", new_loca);
        out_tables.insert(*b"glyf", new_glyf);

        assemble_ttf(&out_tables)
    }

    fn parse_loca_offsets(&self, loca: &[u8], glyf_len: usize) -> Result<Vec<usize>> {
        let count = usize::from(self.num_glyphs) + 1;
        let mut offsets = Vec::with_capacity(count);
        match self.index_to_loc_format {
            0 => {
                if loca.len() < count * 2 {
                    return Err(font_error("short loca table is truncated"));
                }
                for index in 0..count {
                    let offset = usize::from(read_u16(loca, index * 2)?) * 2;
                    if offset > glyf_len {
                        return Err(font_error("loca offset exceeds glyf length"));
                    }
                    offsets.push(offset);
                }
            }
            1 => {
                if loca.len() < count * 4 {
                    return Err(font_error("long loca table is truncated"));
                }
                for index in 0..count {
                    let offset = read_u32(loca, index * 4)? as usize;
                    if offset > glyf_len {
                        return Err(font_error("loca offset exceeds glyf length"));
                    }
                    offsets.push(offset);
                }
            }
            _ => return Err(font_error("unsupported indexToLocFormat")),
        }
        for pair in offsets.windows(2) {
            if pair[0] > pair[1] {
                return Err(font_error("loca offsets are not monotonic"));
            }
        }
        Ok(offsets)
    }
}

fn composite_components(glyph_slice: &[u8]) -> Result<Vec<u16>> {
    if glyph_slice.len() < 10 {
        return Ok(Vec::new());
    }
    let contours = read_i16(glyph_slice, 0)?;
    if contours >= 0 {
        return Ok(Vec::new());
    }
    let mut components = Vec::new();
    let mut pos = 10_usize;
    for _ in 0..64 {
        if pos + 4 > glyph_slice.len() {
            return Err(font_error("truncated composite glyph record"));
        }
        let flags = read_u16(glyph_slice, pos)?;
        let component_gid = read_u16(glyph_slice, pos + 2)?;
        components.push(component_gid);
        pos += 4;
        pos += if flags & 0x0001 != 0 { 4 } else { 2 };
        if flags & 0x0008 != 0 {
            pos += 2;
        } else if flags & 0x0040 != 0 {
            pos += 4;
        } else if flags & 0x0080 != 0 {
            pos += 8;
        }
        if flags & 0x0020 == 0 {
            break;
        }
    }
    Ok(components)
}

fn assemble_ttf(tables: &BTreeMap<[u8; 4], Vec<u8>>) -> Result<Vec<u8>> {
    let num_tables = u16::try_from(tables.len()).map_err(|_| font_error("too many tables"))?;
    let mut entry_selector = 0_u16;
    let mut max_pow2 = 1_u16;
    while max_pow2.saturating_mul(2) <= num_tables {
        max_pow2 *= 2;
        entry_selector += 1;
    }
    let search_range = max_pow2 * 16;
    let range_shift = num_tables * 16 - search_range;

    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    out.extend_from_slice(&num_tables.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());

    let mut data_offset = 12 + usize::from(num_tables) * 16;
    let mut head_offset = None;
    for (&tag, bytes) in tables {
        if tag == *b"head" {
            head_offset = Some(data_offset);
        }
        let checksum = sfnt_checksum(bytes);
        let offset_u32 = u32::try_from(data_offset).map_err(|_| font_error("font too large"))?;
        let length_u32 = u32::try_from(bytes.len()).map_err(|_| font_error("table too large"))?;
        out.extend_from_slice(&tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&offset_u32.to_be_bytes());
        out.extend_from_slice(&length_u32.to_be_bytes());
        let padded = (bytes.len() + 3) & !3;
        data_offset += padded;
    }

    for bytes in tables.values() {
        out.extend_from_slice(bytes);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }

    if let Some(offset) = head_offset {
        let adjustment = 0xB1B0_AFBA_u32.wrapping_sub(sfnt_checksum(&out));
        out[offset + 8..offset + 12].copy_from_slice(&adjustment.to_be_bytes());
    }
    Ok(out)
}

fn sfnt_checksum(bytes: &[u8]) -> u32 {
    let mut sum = 0_u32;
    let mut chunks = bytes.chunks_exact(4);
    for chunk in chunks.by_ref() {
        sum = sum.wrapping_add(u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    let remainder = chunks.remainder();
    if !remainder.is_empty() {
        let mut padded = [0_u8; 4];
        padded[..remainder.len()].copy_from_slice(remainder);
        sum = sum.wrapping_add(u32::from_be_bytes(padded));
    }
    sum
}

fn find_cmap_format4(cmap: &[u8]) -> Result<&[u8]> {
    if cmap.len() < 4 {
        return Err(font_error("cmap table is truncated"));
    }
    let num_subtables = usize::from(read_u16(cmap, 2)?);
    let mut fallback = None;
    for index in 0..num_subtables {
        let pos = 4 + index * 8;
        let platform_id = read_u16(cmap, pos)?;
        let encoding_id = read_u16(cmap, pos + 2)?;
        let offset = read_u32(cmap, pos + 4)? as usize;
        if offset + 14 > cmap.len() {
            continue;
        }
        let format = read_u16(cmap, offset)?;
        if format != 4 {
            continue;
        }
        let subtable = &cmap[offset..];
        if (platform_id == 3 && encoding_id == 1) || (platform_id == 0 && encoding_id == 3) {
            return Ok(subtable);
        }
        fallback = Some(subtable);
    }
    fallback.ok_or_else(|| font_error("no Unicode format 4 cmap subtable found"))
}

fn table<'a>(tables: &BTreeMap<[u8; 4], &'a [u8]>, tag: [u8; 4]) -> Result<&'a [u8]> {
    tables
        .get(&tag)
        .copied()
        .ok_or_else(|| font_error("missing required TrueType table"))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| font_error("unexpected EOF reading u16"))?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_i16(bytes: &[u8], offset: usize) -> Result<i16> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| font_error("unexpected EOF reading i16"))?;
    Ok(i16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| font_error("unexpected EOF reading u32"))?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn font_error(message: &str) -> Error {
    Error::WriteFailed(format!("embedded font error: {message}"))
}
