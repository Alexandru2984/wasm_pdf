use std::collections::BTreeSet;
use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat, dictionary};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::ttf_subset::embed_winansi_truetype_dict;
use crate::{Error, Result, load_document, save_document, validate_input_size};

const STANDARD_BASE14_FONTS: [&str; 14] = [
    "Courier",
    "Courier-Bold",
    "Courier-Oblique",
    "Courier-BoldOblique",
    "Helvetica",
    "Helvetica-Bold",
    "Helvetica-Oblique",
    "Helvetica-BoldOblique",
    "Times-Roman",
    "Times-Bold",
    "Times-Italic",
    "Times-BoldItalic",
    "Symbol",
    "ZapfDingbats",
];

const FORBIDDEN_ACTIVE_KEYS: [&[u8]; 7] = [
    b"JavaScript",
    b"JS",
    b"AA",
    b"Launch",
    b"RichMedia",
    b"Movie",
    b"Sound",
];

const FORBIDDEN_ANNOT_SUBTYPES: [&[u8]; 6] = [
    b"Sound",
    b"Movie",
    b"Screen",
    b"3D",
    b"FileAttachment",
    b"RichMedia",
];

/// Single rule check inside a [`PdfAValidationReport`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PdfACheckItem {
    pub id: String,
    pub label: String,
    pub passed: bool,
    pub detail: String,
}

/// Compliance report for ISO 19005-2 (PDF/A-2b).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PdfAValidationReport {
    pub compliant: bool,
    pub conformance: String,
    pub checks: Vec<PdfACheckItem>,
    pub unembedded_fonts: Vec<String>,
    pub summary: String,
}

/// Options controlling PDF/A-2b archival conversion.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct PdfAConvertOptions {
    /// Optional document title synchronized across `/Info` and XMP `dc:title`.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional document author synchronized across `/Info` and XMP `dc:creator`.
    #[serde(default)]
    pub author: Option<String>,
    /// UTC timestamp in Unix seconds for `xmp:ModifyDate` / `/ModDate`.
    #[serde(default)]
    pub timestamp_unix: Option<i64>,
}

/// Result returned by [`convert_to_pdfa2b`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PdfAConvertResult {
    pub pdf: Vec<u8>,
    pub report: PdfAValidationReport,
}

/// Convert a PDF document toward ISO 19005-2 (**PDF/A-2b**) archival compliance
/// and return both the converted PDF bytes and an honest compliance report.
///
/// Conversion performs:
/// - PDF 1.7 header with 4-byte binary comment (`%\xE2\xE3\xCF\xD3`);
/// - permanent/changing trailer `/ID`;
/// - re-encoding any `/LZWDecode` streams to `/FlateDecode`;
/// - stripping forbidden active content (`/JavaScript`, `/JS`, `/AA`, `/Launch`,
///   multimedia annotations, `/EmbeddedFiles`, `/NeedAppearances`);
/// - substituting unembedded standard Base-14 Type1 fonts with an embedded
///   `WinAnsi` `DejaVuSans` TrueType subset (`/FontFile2`);
/// - embedding a minimal IEC 61966-2.1 sRGB ICC v2.1 profile under catalog
///   `/OutputIntents` (`GTS_PDFA1`);
/// - writing an uncompressed XMP `/Metadata` stream declaring `pdfaid:part=2`
///   and `pdfaid:conformance=B`, synchronized with trailer `/Info`.
///
/// Non-Base-14 unembedded fonts cannot be guessed safely and are reported
/// transparently in `report.unembedded_fonts`.
///
/// # Errors
///
/// Returns an error for oversized, malformed, or encrypted PDF documents.
pub fn convert_to_pdfa2b(
    document: &[u8],
    options: &PdfAConvertOptions,
) -> Result<PdfAConvertResult> {
    validate_input_size([document])?;
    let mut doc = load_document(document, 0)?;

    "1.7".clone_into(&mut doc.version);
    doc.binary_mark = vec![0xE2, 0xE3, 0xCF, 0xD3];
    ensure_trailer_id(&mut doc)?;

    recompress_lzw_streams(&mut doc)?;
    strip_forbidden_active_content(&mut doc);
    embed_unembedded_base14_fonts(&mut doc)?;
    attach_srgb_output_intent(&mut doc)?;

    let timestamp = resolve_timestamp(options.timestamp_unix);
    synchronize_info_and_xmp(&mut doc, options, timestamp)?;

    doc.prune_objects();
    let pdf = save_document(&mut doc)?;
    let report = validate_pdfa2b(&pdf)?;
    Ok(PdfAConvertResult { pdf, report })
}

/// Independently validate a PDF document against core ISO 19005-2 (PDF/A-2b)
/// archival requirements.
///
/// # Errors
///
/// Returns an error for oversized or unparseable PDF documents.
pub fn validate_pdfa2b(document: &[u8]) -> Result<PdfAValidationReport> {
    validate_input_size([document])?;
    let doc = Document::load_mem(document).map_err(|error| Error::InvalidPdf {
        input_index: 0,
        reason: error.to_string(),
    })?;

    let (checks, unembedded_fonts) = collect_pdfa_checks(document, &doc);
    let passed_count = checks.iter().filter(|c| c.passed).count();
    let total_count = checks.len();
    let compliant = passed_count == total_count;
    let summary = if compliant {
        format!("Conform PDF/A-2b ({passed_count}/{total_count} verificări ISO 19005-2 trecute).")
    } else {
        format!(
            "Neconform PDF/A-2b ({passed_count}/{total_count} verificări trecute; {} probleme detectate).",
            total_count - passed_count
        )
    };

    Ok(PdfAValidationReport {
        compliant,
        conformance: "PDF/A-2b".to_owned(),
        checks,
        unembedded_fonts,
        summary,
    })
}

fn collect_pdfa_checks(document: &[u8], doc: &Document) -> (Vec<PdfACheckItem>, Vec<String>) {
    let mut checks = Vec::with_capacity(10);
    checks.push(check_item(
        "binary_header",
        "Antet binar PDF (§6.1.2)",
        has_binary_header_comment(document),
        "Linia 2 conține cel puțin 4 octeți binari (>= 0x80).",
        "Lipsește comentariul binar cu ≥4 octeți >127 după antetul %PDF.",
    ));
    checks.push(check_item(
        "not_encrypted",
        "Fără criptare (§6.1.4)",
        !doc.is_encrypted() && !doc.was_encrypted(),
        "Documentul nu este criptat.",
        "PDF/A interzice criptarea documentelor.",
    ));
    let has_id = doc
        .trailer
        .get(b"ID")
        .ok()
        .and_then(|obj| obj.as_array().ok())
        .is_some_and(|arr| arr.len() >= 2);
    checks.push(check_item(
        "trailer_id",
        "Identificator /ID în trailer (§6.1.3)",
        has_id,
        "Trailer-ul conține perechea /ID permanentă și de versiune.",
        "Lipsește vectorul /ID din trailer.",
    ));

    let (xmp_ok, xmp_detail, xmp_text) = check_xmp_metadata(doc);
    checks.push(PdfACheckItem {
        id: "xmp_metadata".to_owned(),
        label: "Metadate XMP PDF/A-2b (§6.6.2)".to_owned(),
        passed: xmp_ok,
        detail: xmp_detail,
    });
    let (sync_ok, sync_detail) = check_info_xmp_sync(doc, xmp_text.as_deref());
    checks.push(PdfACheckItem {
        id: "metadata_sync".to_owned(),
        label: "Sincronizare /Info ↔ XMP (§6.6.3)".to_owned(),
        passed: sync_ok,
        detail: sync_detail,
    });
    let (icc_ok, icc_detail) = check_output_intent_icc(doc);
    checks.push(PdfACheckItem {
        id: "output_intent_icc".to_owned(),
        label: "OutputIntent GTS_PDFA1 + profil ICC (§6.2.4)".to_owned(),
        passed: icc_ok,
        detail: icc_detail,
    });

    let unembedded_fonts = find_unembedded_fonts(doc);
    checks.push(PdfACheckItem {
        id: "fonts_embedded".to_owned(),
        label: "Toate fonturile încorporate (§6.2.11.4)".to_owned(),
        passed: unembedded_fonts.is_empty(),
        detail: if unembedded_fonts.is_empty() {
            "Toate fonturile referite au programele de font încorporate.".to_owned()
        } else {
            format!("Fonturi neîncorporate: {}", unembedded_fonts.join(", "))
        },
    });
    checks.push(check_item(
        "no_lzw",
        "Fără filtre LZWDecode interzise (§6.1.10)",
        !document_uses_lzw(doc),
        "Niciun stream nu folosește /LZWDecode.",
        "Există stream-uri comprimate cu /LZWDecode (interzis în PDF/A).",
    ));
    let active_findings = find_forbidden_active_content(doc);
    checks.push(PdfACheckItem {
        id: "no_active_content".to_owned(),
        label: "Fără JavaScript, acțiuni automate sau multimedia (§6.4–6.5)".to_owned(),
        passed: active_findings.is_empty(),
        detail: if active_findings.is_empty() {
            "Nu există JavaScript, /AA, /Launch sau adnotări multimedia interzise.".to_owned()
        } else {
            format!(
                "Elemente interzise detectate: {}",
                active_findings.join(", ")
            )
        },
    });
    checks.push(check_item(
        "acroform_appearances",
        "Formulare fără /NeedAppearances (§6.4.1)",
        !has_need_appearances(doc),
        "AcroForm nu depinde de regenerare dinamică /NeedAppearances.",
        "AcroForm conține /NeedAppearances true (interzis în PDF/A).",
    ));
    (checks, unembedded_fonts)
}

fn check_item(
    id: &str,
    label: &str,
    passed: bool,
    ok_detail: &str,
    fail_detail: &str,
) -> PdfACheckItem {
    PdfACheckItem {
        id: id.to_owned(),
        label: label.to_owned(),
        passed,
        detail: if passed { ok_detail } else { fail_detail }.to_owned(),
    }
}

fn ensure_trailer_id(doc: &mut Document) -> Result<()> {
    let valid = doc
        .trailer
        .get(b"ID")
        .ok()
        .and_then(|o| o.as_array().ok())
        .is_some_and(|arr| arr.len() >= 2);
    if valid {
        return Ok(());
    }
    let mut id_bytes = [0_u8; 16];
    getrandom::fill(&mut id_bytes).map_err(|error| Error::PdfAError {
        reason: format!("failed to generate trailer /ID: {error}"),
    })?;
    let id_obj = Object::String(id_bytes.to_vec(), StringFormat::Hexadecimal);
    doc.trailer
        .set("ID", Object::Array(vec![id_obj.clone(), id_obj]));
    Ok(())
}

fn recompress_lzw_streams(doc: &mut Document) -> Result<()> {
    let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
    for id in ids {
        let uses_lzw = doc
            .objects
            .get(&id)
            .and_then(|obj| obj.as_stream().ok())
            .is_some_and(|stream| stream_has_lzw(doc, &stream.dict));
        if !uses_lzw {
            continue;
        }
        let decoded = doc
            .objects
            .get(&id)
            .and_then(|obj| obj.as_stream().ok())
            .and_then(|stream| stream.decompressed_content().ok())
            .ok_or_else(|| Error::PdfAError {
                reason: format!("failed to decompress LZW stream {id:?}"),
            })?;
        let compressed = zlib_compress(&decoded)?;
        if let Some(Object::Stream(stream)) = doc.objects.get_mut(&id) {
            stream.content = compressed;
            stream
                .dict
                .set("Filter", Object::Name(b"FlateDecode".to_vec()));
            stream.dict.remove(b"DecodeParms");
            stream.dict.set(
                "Length",
                Object::Integer(i64::try_from(stream.content.len()).unwrap_or(0)),
            );
        }
    }
    Ok(())
}

fn strip_forbidden_active_content(doc: &mut Document) {
    let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
    for id in ids {
        let Some(Object::Dictionary(dict)) = doc.objects.get_mut(&id) else {
            continue;
        };
        for key in FORBIDDEN_ACTIVE_KEYS {
            dict.remove(key);
        }
        if dict.has_type(b"Catalog") {
            dict.remove(b"OpenAction");
            if let Ok(Object::Dictionary(names)) = dict.get_mut(b"Names") {
                names.remove(b"JavaScript");
                names.remove(b"EmbeddedFiles");
            }
            if let Ok(Object::Dictionary(acro)) = dict.get_mut(b"AcroForm") {
                acro.remove(b"NeedAppearances");
            }
        }
        // Strip /NeedAppearances if AcroForm is an indirect object.
        if dict.get(b"Fields").is_ok() && dict.get(b"NeedAppearances").is_ok() {
            dict.remove(b"NeedAppearances");
        }
        // Ensure surviving annotations have the Print flag set (bit 2 = 4).
        if dict.has_type(b"Annot") || dict.get(b"Subtype").is_ok() && dict.get(b"Rect").is_ok() {
            let flags = dict.get(b"F").and_then(Object::as_i64).unwrap_or(0);
            dict.set("F", Object::Integer(flags | 4));
        }
    }

    // Filter out forbidden annotation subtypes from every page's /Annots array.
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    for page_id in pages {
        let annots_list = doc
            .get_dictionary(page_id)
            .ok()
            .and_then(|p| p.get(b"Annots").ok())
            .and_then(|o| doc.dereference(o).ok())
            .and_then(|(_, o)| o.as_array().ok().cloned());
        let Some(items) = annots_list else {
            continue;
        };
        let filtered: Vec<Object> = items
            .into_iter()
            .filter(|item| {
                let subtype = doc
                    .dereference(item)
                    .ok()
                    .and_then(|(_, o)| o.as_dict().ok())
                    .and_then(|d| d.get(b"Subtype").ok())
                    .and_then(|v| v.as_name().ok());
                !subtype.is_some_and(|st| FORBIDDEN_ANNOT_SUBTYPES.contains(&st))
            })
            .collect();
        if let Ok(page) = doc.get_dictionary_mut(page_id) {
            if filtered.is_empty() {
                page.remove(b"Annots");
            } else {
                page.set("Annots", Object::Array(filtered));
            }
        }
    }
}

fn embed_unembedded_base14_fonts(doc: &mut Document) -> Result<()> {
    let candidates: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter_map(|(&id, obj)| {
            let dict = obj.as_dict().ok()?;
            if !dict.has_type(b"Font") {
                return None;
            }
            if is_font_embedded(doc, dict) {
                return None;
            }
            let base_font = dict
                .get(b"BaseFont")
                .and_then(Object::as_name)
                .ok()
                .map(|b| String::from_utf8_lossy(b).into_owned())?;
            let stripped = base_font
                .split_once('+')
                .map_or(base_font.as_str(), |(_, tail)| tail);
            STANDARD_BASE14_FONTS.contains(&stripped).then_some(id)
        })
        .collect();

    if candidates.is_empty() {
        return Ok(());
    }

    let replacement = embed_winansi_truetype_dict(doc)?;
    for font_id in candidates {
        doc.objects
            .insert(font_id, Object::Dictionary(replacement.clone()));
    }
    Ok(())
}

fn attach_srgb_output_intent(doc: &mut Document) -> Result<()> {
    let icc_raw = build_minimal_srgb_icc_v2();
    let icc_compressed = zlib_compress(&icc_raw)?;
    let icc_stream_id = doc.add_object(Stream::new(
        dictionary! {
            "N" => 3_i64,
            "Alternate" => "DeviceRGB",
            "Filter" => "FlateDecode",
        },
        icc_compressed,
    ));

    let intent_id = doc.add_object(dictionary! {
        "Type" => "OutputIntent",
        "S" => "GTS_PDFA1",
        "OutputConditionIdentifier" => Object::string_literal("sRGB IEC61966-2.1"),
        "RegistryName" => Object::string_literal("http://www.color.org"),
        "Info" => Object::string_literal("sRGB IEC61966-2.1"),
        "DestOutputProfile" => icc_stream_id,
    });

    let catalog = doc.catalog_mut().map_err(|error| Error::PdfAError {
        reason: format!("invalid catalog: {error}"),
    })?;
    catalog.set(
        "OutputIntents",
        Object::Array(vec![Object::Reference(intent_id)]),
    );
    Ok(())
}

fn synchronize_info_and_xmp(
    doc: &mut Document,
    options: &PdfAConvertOptions,
    timestamp: OffsetDateTime,
) -> Result<()> {
    let existing_info = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| doc.dereference(o).ok())
        .and_then(|(_, o)| o.as_dict().ok())
        .cloned()
        .unwrap_or_default();

    let title = options
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| read_info_str(doc, &existing_info, b"Title"))
        .unwrap_or_else(|| "PDF/A-2b Document".to_owned());
    let author = options
        .author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| read_info_str(doc, &existing_info, b"Author"));
    let subject = read_info_str(doc, &existing_info, b"Subject");
    let keywords = read_info_str(doc, &existing_info, b"Keywords");
    let creator = read_info_str(doc, &existing_info, b"Creator")
        .unwrap_or_else(|| "PDF Editor Rust/WASM".to_owned());
    let producer = "PDF Editor Rust/WASM (ISO 19005-2)".to_owned();

    let pdf_date = format!(
        "D:{:04}{:02}{:02}{:02}{:02}{:02}Z",
        timestamp.year(),
        u8::from(timestamp.month()),
        timestamp.day(),
        timestamp.hour(),
        timestamp.minute(),
        timestamp.second(),
    );
    let iso_date = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        timestamp.year(),
        u8::from(timestamp.month()),
        timestamp.day(),
        timestamp.hour(),
        timestamp.minute(),
        timestamp.second(),
    );

    let mut info = Dictionary::new();
    info.set("Title", pdf_info_string(&title));
    if let Some(ref a) = author {
        info.set("Author", pdf_info_string(a));
    }
    if let Some(ref s) = subject {
        info.set("Subject", pdf_info_string(s));
    }
    if let Some(ref k) = keywords {
        info.set("Keywords", pdf_info_string(k));
    }
    info.set("Creator", pdf_info_string(&creator));
    info.set("Producer", pdf_info_string(&producer));
    info.set("CreationDate", Object::string_literal(pdf_date.as_str()));
    info.set("ModDate", Object::string_literal(pdf_date.as_str()));

    let info_id = doc.add_object(Object::Dictionary(info));
    doc.trailer.set("Info", Object::Reference(info_id));

    let xmp_xml = build_pdfa2b_xmp(
        &title,
        author.as_deref(),
        subject.as_deref(),
        keywords.as_deref(),
        &creator,
        &producer,
        &iso_date,
    );
    // ISO 19005-2 §6.6.2.1: XMP metadata stream MUST NOT be filtered/compressed.
    let meta_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "Metadata",
            "Subtype" => "XML",
        },
        xmp_xml.into_bytes(),
    ));
    let catalog = doc.catalog_mut().map_err(|error| Error::PdfAError {
        reason: format!("invalid catalog: {error}"),
    })?;
    catalog.set("Metadata", Object::Reference(meta_id));
    Ok(())
}

fn build_pdfa2b_xmp(
    title: &str,
    author: Option<&str>,
    subject: Option<&str>,
    keywords: Option<&str>,
    creator: &str,
    producer: &str,
    iso_date: &str,
) -> String {
    use std::fmt::Write as _;
    let mut extra = String::new();
    if let Some(a) = author {
        let _ = writeln!(
            extra,
            "      <dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>",
            xml_escape(a)
        );
    }
    if let Some(s) = subject {
        let _ = writeln!(
            extra,
            "      <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:description>",
            xml_escape(s)
        );
    }
    if let Some(k) = keywords {
        let _ = writeln!(
            extra,
            "      <pdf:Keywords>{}</pdf:Keywords>",
            xml_escape(k)
        );
    }
    format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
  <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
    <rdf:Description rdf:about=\"\"\n\
      xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\"\n\
      xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n\
      xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\"\n\
      xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">\n\
      <pdfaid:part>2</pdfaid:part>\n\
      <pdfaid:conformance>B</pdfaid:conformance>\n\
      <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>\n\
{extra}\
      <pdf:Producer>{}</pdf:Producer>\n\
      <xmp:CreatorTool>{}</xmp:CreatorTool>\n\
      <xmp:CreateDate>{iso_date}</xmp:CreateDate>\n\
      <xmp:ModifyDate>{iso_date}</xmp:ModifyDate>\n\
    </rdf:Description>\n\
  </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>",
        xml_escape(title),
        xml_escape(producer),
        xml_escape(creator),
    )
}

/// Construct a minimal spec-compliant IEC 61966-2.1 sRGB ICC v2.1 profile in pure Rust.
fn build_minimal_srgb_icc_v2() -> Vec<u8> {
    let mut header = vec![0_u8; 128];
    // Version 2.1.0.0
    header[8..12].copy_from_slice(&[0x02, 0x10, 0x00, 0x00]);
    header[12..16].copy_from_slice(b"mntr"); // Display device profile
    header[16..20].copy_from_slice(b"RGB "); // Data colour space
    header[20..24].copy_from_slice(b"XYZ "); // PCS
    // Creation date: 2026-01-01 00:00:00
    header[24..26].copy_from_slice(&2026_u16.to_be_bytes());
    header[26..28].copy_from_slice(&1_u16.to_be_bytes());
    header[28..30].copy_from_slice(&1_u16.to_be_bytes());
    header[36..40].copy_from_slice(b"acsp"); // Profile file signature
    header[40..44].copy_from_slice(b"APPL");
    // PCS illuminant D50 (0.9642, 1.0000, 0.8249) in s15Fixed16Number
    header[68..72].copy_from_slice(&0x0000_F6D6_i32.to_be_bytes());
    header[72..76].copy_from_slice(&0x0001_0000_i32.to_be_bytes());
    header[76..80].copy_from_slice(&0x0000_D32D_i32.to_be_bytes());

    let desc_data = icc_desc_tag(b"sRGB IEC61966-2.1");
    let cprt_data = icc_text_tag(b"Public Domain");
    let wtpt_data = icc_xyz_tag(0x0000_F6D6, 0x0001_0000, 0x0000_D32D);
    let rxyz_data = icc_xyz_tag(0x0000_6FA2, 0x0000_38F5, 0x0000_0390);
    let gxyz_data = icc_xyz_tag(0x0000_6299, 0x0000_B785, 0x0000_18DA);
    let bxyz_data = icc_xyz_tag(0x0000_24A0, 0x0000_0F84, 0x0000_B6CF);
    let trc_data = icc_gamma_curv_tag(0x0233); // gamma ~2.2

    // 9 tags (rTRC, gTRC, bTRC share trc_data cleanly per ICC.1).
    let unique_blobs: [(&[u8; 4], &[u8]); 7] = [
        (b"desc", &desc_data),
        (b"cprt", &cprt_data),
        (b"wtpt", &wtpt_data),
        (b"rXYZ", &rxyz_data),
        (b"gXYZ", &gxyz_data),
        (b"bXYZ", &bxyz_data),
        (b"rTRC", &trc_data),
    ];

    let tag_count = 9_u32;
    let table_start = 128_usize;
    let mut data_offset = table_start + 4 + (tag_count as usize) * 12;
    let mut entries: Vec<([u8; 4], u32, u32)> = Vec::with_capacity(9);
    let mut data_section = Vec::new();
    let mut trc_offset = 0_u32;
    let mut trc_len = 0_u32;

    for (sig, blob) in unique_blobs {
        let off = u32::try_from(data_offset).unwrap_or(0);
        let len = u32::try_from(blob.len()).unwrap_or(0);
        if sig == b"rTRC" {
            trc_offset = off;
            trc_len = len;
        }
        entries.push((*sig, off, len));
        data_section.extend_from_slice(blob);
        let pad = (4 - (blob.len() % 4)) % 4;
        data_section.resize(data_section.len() + pad, 0);
        data_offset += blob.len() + pad;
    }
    entries.push((*b"gTRC", trc_offset, trc_len));
    entries.push((*b"bTRC", trc_offset, trc_len));

    let total_size = u32::try_from(data_offset).unwrap_or(0);
    header[0..4].copy_from_slice(&total_size.to_be_bytes());

    let mut out = Vec::with_capacity(data_offset);
    out.extend_from_slice(&header);
    out.extend_from_slice(&tag_count.to_be_bytes());
    for (sig, off, len) in entries {
        out.extend_from_slice(&sig);
        out.extend_from_slice(&off.to_be_bytes());
        out.extend_from_slice(&len.to_be_bytes());
    }
    out.extend_from_slice(&data_section);
    out
}

fn icc_desc_tag(ascii: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(90 + ascii.len());
    out.extend_from_slice(b"desc");
    out.extend_from_slice(&[0; 4]);
    let len_with_nul = u32::try_from(ascii.len() + 1).unwrap_or(1);
    out.extend_from_slice(&len_with_nul.to_be_bytes());
    out.extend_from_slice(ascii);
    out.push(0);
    out.extend_from_slice(&[0; 8]); // Unicode lang + count = 0
    out.extend_from_slice(&[0; 3]); // ScriptCode code + count = 0
    out.extend_from_slice(&[0; 67]); // Macintosh description
    out
}

fn icc_text_tag(ascii: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(9 + ascii.len());
    out.extend_from_slice(b"text");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(ascii);
    out.push(0);
    out
}

fn icc_xyz_tag(x: i32, y: i32, z: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(20);
    out.extend_from_slice(b"XYZ ");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&x.to_be_bytes());
    out.extend_from_slice(&y.to_be_bytes());
    out.extend_from_slice(&z.to_be_bytes());
    out
}

fn icc_gamma_curv_tag(gamma_u8fixed8: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(14);
    out.extend_from_slice(b"curv");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&1_u32.to_be_bytes());
    out.extend_from_slice(&gamma_u8fixed8.to_be_bytes());
    out
}

// --- Validation helpers ---

fn has_binary_header_comment(bytes: &[u8]) -> bool {
    let Some(nl) = bytes.iter().position(|&b| b == b'\n' || b == b'\r') else {
        return false;
    };
    let mut rest = &bytes[nl + 1..];
    if rest.first() == Some(&b'\n') {
        rest = &rest[1..];
    }
    if rest.first() != Some(&b'%') {
        return false;
    }
    let line_end = rest
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
        .unwrap_or(rest.len().min(64));
    rest[1..line_end].iter().filter(|&&b| b >= 0x80).count() >= 4
}

fn check_xmp_metadata(doc: &Document) -> (bool, String, Option<String>) {
    let Ok(catalog) = doc.catalog() else {
        return (false, "Lipsește catalogul PDF.".to_owned(), None);
    };
    let Ok(meta_ref) = catalog.get(b"Metadata") else {
        return (
            false,
            "Lipsește stream-ul /Metadata XMP din catalog.".to_owned(),
            None,
        );
    };
    let Ok((_, Object::Stream(stream))) = doc.dereference(meta_ref) else {
        return (false, "/Metadata nu este un stream valid.".to_owned(), None);
    };
    if stream.dict.get(b"Filter").is_ok() {
        return (
            false,
            "Stream-ul /Metadata XMP este comprimat (ISO 19005-2 cere XMP necomprimat).".to_owned(),
            None,
        );
    }
    let xml = String::from_utf8_lossy(&stream.content).into_owned();
    let has_part2 =
        xml.contains("<pdfaid:part>2</pdfaid:part>") || xml.contains("pdfaid:part=\"2\"");
    let has_conf_b = xml.contains("<pdfaid:conformance>B</pdfaid:conformance>")
        || xml.contains("pdfaid:conformance=\"B\"");
    if has_part2 && has_conf_b {
        (
            true,
            "Stream XMP necomprimat cu pdfaid:part=2 și pdfaid:conformance=B.".to_owned(),
            Some(xml),
        )
    } else {
        (
            false,
            "Stream-ul XMP nu declară pdfaid:part=2 și pdfaid:conformance=B.".to_owned(),
            Some(xml),
        )
    }
}

fn check_info_xmp_sync(doc: &Document, xmp: Option<&str>) -> (bool, String) {
    let Some(xml) = xmp else {
        return (
            false,
            "Nu se poate verifica sincronizarea fără XMP valid.".to_owned(),
        );
    };
    let Ok(info_obj) = doc.trailer.get(b"Info") else {
        return (
            true,
            "Nu există dicționar /Info în conflict cu XMP.".to_owned(),
        );
    };
    let Ok((_, Object::Dictionary(info))) = doc.dereference(info_obj) else {
        return (true, "Dicționar /Info absent.".to_owned());
    };
    if let Some(title) = read_info_str(doc, info, b"Title")
        && !xml.contains(&xml_escape(&title))
    {
        return (
            false,
            "Titlul din /Info nu este sincronizat cu dc:title din XMP.".to_owned(),
        );
    }
    if let Some(author) = read_info_str(doc, info, b"Author")
        && !xml.contains(&xml_escape(&author))
    {
        return (
            false,
            "Autorul din /Info nu este sincronizat cu dc:creator din XMP.".to_owned(),
        );
    }
    (
        true,
        "Câmpurile /Info sunt sincronizate cu metadatele XMP.".to_owned(),
    )
}

fn check_output_intent_icc(doc: &Document) -> (bool, String) {
    let Ok(catalog) = doc.catalog() else {
        return (false, "Catalog PDF lipsă.".to_owned());
    };
    let Ok(intents_obj) = catalog.get(b"OutputIntents") else {
        return (false, "Lipsește /OutputIntents din catalog.".to_owned());
    };
    let Ok((_, Object::Array(intents))) = doc.dereference(intents_obj) else {
        return (false, "/OutputIntents nu este un vector valid.".to_owned());
    };
    for item in intents {
        let Ok((_, Object::Dictionary(dict))) = doc.dereference(item) else {
            continue;
        };
        if dict.get(b"S").and_then(Object::as_name).ok() != Some(b"GTS_PDFA1") {
            continue;
        }
        let Ok(profile_ref) = dict.get(b"DestOutputProfile") else {
            continue;
        };
        let Ok((_, Object::Stream(icc_stream))) = doc.dereference(profile_ref) else {
            continue;
        };
        let n_val = icc_stream.dict.get(b"N").and_then(Object::as_i64).ok();
        let raw = icc_stream
            .decompressed_content()
            .unwrap_or_else(|_| icc_stream.content.clone());
        if matches!(n_val, Some(1 | 3 | 4)) && raw.len() >= 128 && &raw[36..40] == b"acsp" {
            return (
                true,
                format!(
                    "OutputIntent GTS_PDFA1 cu profil ICC valid (N={}, {} bytes).",
                    n_val.unwrap_or(3),
                    raw.len()
                ),
            );
        }
    }
    (
        false,
        "Lipsește un /OutputIntent GTS_PDFA1 cu profil ICC valid (semnătură acsp).".to_owned(),
    )
}

fn find_unembedded_fonts(doc: &Document) -> Vec<String> {
    let mut missing = BTreeSet::new();
    for obj in doc.objects.values() {
        let Ok(dict) = obj.as_dict() else {
            continue;
        };
        if !dict.has_type(b"Font") {
            continue;
        }
        let subtype = dict.get(b"Subtype").and_then(Object::as_name).ok();
        // Type3 fonts define their glyphs inline in /CharProcs; CIDFontType* checked via Type0.
        if matches!(subtype, Some(b"Type3" | b"CIDFontType0" | b"CIDFontType2")) {
            continue;
        }
        if !is_font_embedded(doc, dict) {
            let name = dict
                .get(b"BaseFont")
                .and_then(Object::as_name)
                .ok()
                .map_or_else(
                    || "UnnamedFont".to_owned(),
                    |b| String::from_utf8_lossy(b).into_owned(),
                );
            missing.insert(name);
        }
    }
    missing.into_iter().collect()
}

fn is_font_embedded(doc: &Document, font_dict: &Dictionary) -> bool {
    if font_dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type0") {
        let desc_ok = font_dict
            .get(b"DescendantFonts")
            .ok()
            .and_then(|o| doc.dereference(o).ok())
            .and_then(|(_, o)| o.as_array().ok())
            .and_then(|arr| arr.first())
            .and_then(|first| doc.dereference(first).ok())
            .and_then(|(_, o)| o.as_dict().ok())
            .is_some_and(|cid_dict| descriptor_has_font_stream(doc, cid_dict));
        return desc_ok;
    }
    descriptor_has_font_stream(doc, font_dict)
}

fn descriptor_has_font_stream(doc: &Document, dict: &Dictionary) -> bool {
    let Ok(desc_obj) = dict.get(b"FontDescriptor") else {
        return false;
    };
    let Ok((_, Object::Dictionary(desc))) = doc.dereference(desc_obj) else {
        return false;
    };
    desc.get(b"FontFile").is_ok()
        || desc.get(b"FontFile2").is_ok()
        || desc.get(b"FontFile3").is_ok()
}

fn document_uses_lzw(doc: &Document) -> bool {
    doc.objects.values().any(|obj| {
        obj.as_stream()
            .ok()
            .is_some_and(|stream| stream_has_lzw(doc, &stream.dict))
    })
}

fn stream_has_lzw(doc: &Document, dict: &Dictionary) -> bool {
    let Ok(filter_obj) = dict.get(b"Filter") else {
        return false;
    };
    let Ok((_, resolved)) = doc.dereference(filter_obj) else {
        return false;
    };
    match resolved {
        Object::Name(name) => name == b"LZWDecode",
        Object::Array(items) => items
            .iter()
            .any(|item| item.as_name().ok() == Some(b"LZWDecode")),
        _ => false,
    }
}

fn find_forbidden_active_content(doc: &Document) -> Vec<String> {
    let mut found = BTreeSet::new();
    for obj in doc.objects.values() {
        let Ok(dict) = obj.as_dict() else {
            continue;
        };
        for key in FORBIDDEN_ACTIVE_KEYS {
            if dict.get(key).is_ok() {
                found.insert(format!("/{}", String::from_utf8_lossy(key)));
            }
        }
        if let Ok(st) = dict.get(b"Subtype").and_then(Object::as_name)
            && FORBIDDEN_ANNOT_SUBTYPES.contains(&st)
        {
            found.insert(format!("Annot/{}", String::from_utf8_lossy(st)));
        }
    }
    found.into_iter().collect()
}

fn has_need_appearances(doc: &Document) -> bool {
    doc.catalog()
        .ok()
        .and_then(|cat| cat.get(b"AcroForm").ok())
        .and_then(|o| doc.dereference(o).ok())
        .and_then(|(_, o)| o.as_dict().ok())
        .and_then(|acro| acro.get(b"NeedAppearances").ok())
        .and_then(|v| v.as_bool().ok())
        == Some(true)
}

fn resolve_timestamp(unix_seconds: Option<i64>) -> OffsetDateTime {
    if let Some(ts) = unix_seconds
        && let Ok(dt) = OffsetDateTime::from_unix_timestamp(ts)
    {
        return dt;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        OffsetDateTime::now_utc()
    }
    #[cfg(target_arch = "wasm32")]
    {
        OffsetDateTime::from_unix_timestamp(1_767_225_600).unwrap_or(OffsetDateTime::UNIX_EPOCH)
    }
}

fn zlib_compress(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(bytes)
        .map_err(|error| Error::WriteFailed(format!("zlib compress failed: {error}")))?;
    encoder
        .finish()
        .map_err(|error| Error::WriteFailed(format!("zlib finish failed: {error}")))
}

fn read_info_str(doc: &Document, info: &Dictionary, key: &[u8]) -> Option<String> {
    let raw = info.get(key).ok()?;
    let (_, resolved) = doc.dereference(raw).ok()?;
    let bytes = resolved.as_str().ok()?;
    let decoded = if bytes.starts_with(&[0xFE, 0xFF]) {
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn pdf_info_string(text: &str) -> Object {
    if text.is_ascii() {
        Object::string_literal(text)
    } else {
        let mut bytes = Vec::with_capacity(2 + text.len() * 2);
        bytes.extend_from_slice(&[0xFE, 0xFF]);
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        Object::String(bytes, StringFormat::Hexadecimal)
    }
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}
