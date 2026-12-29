use std::collections::BTreeSet;

use der::Encode;
use lopdf::{Dictionary, Document, Object, ObjectId};
use serde::{Deserialize, Serialize};
use x509_cert::Certificate;
use x509_cert::ext::pkix::BasicConstraints;

use crate::sign::cms::{
    compute_digest, der_tlv, oid_label, parse_cms_signed_data, sha256_hex,
    verify_certificate_issued_by, verify_signature_with_cert,
};
use crate::{Error, Result, validate_input_size};

/// Summary of the X.509 signing certificate embedded in a PDF signature.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CertificateSummary {
    pub subject: String,
    pub issuer: String,
    pub serial_hex: String,
    pub not_before: String,
    pub not_after: String,
    pub sha256_fingerprint: String,
    pub is_self_signed: bool,
}

/// Forensic verification result for a single `/Type /Sig` field in a PDF.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct VerifiedSignature {
    pub field_name: String,
    pub filter: Option<String>,
    pub sub_filter: Option<String>,
    pub claimed_name: Option<String>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub signing_time: Option<String>,
    pub algorithm: String,
    pub byte_range: Option<[usize; 4]>,
    pub byte_range_valid: bool,
    pub covers_whole_document: bool,
    pub integrity_valid: bool,
    pub chain_valid: bool,
    pub trusted_by_root: bool,
    pub chain_subjects: Vec<String>,
    pub certificate: Option<CertificateSummary>,
    pub notes: Vec<String>,
}

/// Aggregate signature verification report returned by [`verify_signatures`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SignatureVerificationReport {
    pub signature_count: usize,
    pub all_intact: bool,
    pub signatures: Vec<VerifiedSignature>,
}

/// Inspect and cryptographically verify all digital signatures in a PDF document.
///
/// Validates `/ByteRange` integrity, detached CMS/PKCS#7 cryptographic
/// signatures (ECDSA P-256 and RSA PKCS#1 v1.5 with SHA-256/384/512), and the
/// embedded X.509 certificate chain. Pass `trusted_roots_pem` to evaluate chain
/// trust against explicit root CA certificates; without trusted roots,
/// `trusted_by_root` is honestly reported as `false`.
///
/// # Errors
///
/// Returns an error if the document is oversized, malformed, encrypted, or if
/// `trusted_roots_pem` is provided but invalid PEM.
pub fn verify_signatures(
    document: &[u8],
    trusted_roots_pem: Option<&str>,
) -> Result<SignatureVerificationReport> {
    validate_input_size([document])?;
    let trusted_roots = match trusted_roots_pem {
        Some(pem) if !pem.trim().is_empty() => Certificate::load_pem_chain(pem.as_bytes())
            .map_err(|error| Error::VerificationFailed {
                reason: format!("invalid trusted root CA PEM: {error}"),
            })?,
        _ => Vec::new(),
    };

    let parsed = Document::load_mem(document).map_err(|error| Error::InvalidPdf {
        input_index: 0,
        reason: error.to_string(),
    })?;
    if parsed.is_encrypted() {
        return Err(Error::EncryptedPdf { input_index: 0 });
    }

    let sig_entries = collect_signature_dictionaries(&parsed);
    let mut signatures = Vec::with_capacity(sig_entries.len());
    for (field_name, sig_dict) in sig_entries {
        signatures.push(verify_single_signature(
            document,
            &parsed,
            field_name,
            sig_dict,
            &trusted_roots,
        ));
    }

    let all_intact = !signatures.is_empty()
        && signatures
            .iter()
            .all(|sig| sig.byte_range_valid && sig.integrity_valid);

    Ok(SignatureVerificationReport {
        signature_count: signatures.len(),
        all_intact,
        signatures,
    })
}

fn collect_signature_dictionaries(doc: &Document) -> Vec<(String, &Dictionary)> {
    let mut found = Vec::new();
    let mut seen_sig_ids = BTreeSet::<ObjectId>::new();

    // 1. Walk AcroForm /Fields and Page /Annots for named /FT /Sig fields first.
    for object in doc.objects.values() {
        let Ok(dict) = object.as_dict() else {
            continue;
        };
        let is_sig_field = dict
            .get(b"FT")
            .and_then(Object::as_name)
            .is_ok_and(|name| name == b"Sig");
        if !is_sig_field {
            continue;
        }
        let Ok(v_obj) = dict.get(b"V") else {
            continue;
        };
        let Ok((sig_id, Object::Dictionary(sig_dict))) = doc.dereference(v_obj) else {
            continue;
        };
        if let Some(id) = sig_id
            && !seen_sig_ids.insert(id)
        {
            continue;
        }
        let field_name = read_pdf_string(doc, dict, b"T")
            .unwrap_or_else(|| format!("Signature{}", found.len() + 1));
        found.push((field_name, sig_dict));
    }

    // 2. Fallback: catch any standalone /Type /Sig dictionary not linked to /FT /Sig.
    for (&id, object) in &doc.objects {
        if seen_sig_ids.contains(&id) {
            continue;
        }
        let Ok(dict) = object.as_dict() else {
            continue;
        };
        if dict
            .get(b"Type")
            .and_then(Object::as_name)
            .is_ok_and(|name| name == b"Sig")
        {
            seen_sig_ids.insert(id);
            found.push((format!("Signature{}", found.len() + 1), dict));
        }
    }

    found
}

fn verify_single_signature(
    document: &[u8],
    parsed: &Document,
    field_name: String,
    sig_dict: &Dictionary,
    trusted_roots: &[Certificate],
) -> VerifiedSignature {
    let filter = sig_dict
        .get(b"Filter")
        .and_then(Object::as_name)
        .ok()
        .map(|b| String::from_utf8_lossy(b).into_owned());
    let sub_filter = sig_dict
        .get(b"SubFilter")
        .and_then(Object::as_name)
        .ok()
        .map(|b| String::from_utf8_lossy(b).into_owned());
    let claimed_name = read_pdf_string(parsed, sig_dict, b"Name");
    let reason = read_pdf_string(parsed, sig_dict, b"Reason");
    let location = read_pdf_string(parsed, sig_dict, b"Location");
    let claimed_time = read_pdf_string(parsed, sig_dict, b"M");

    let mut notes = Vec::new();
    let byte_range = parse_byte_range(parsed, sig_dict);
    let contents = sig_dict
        .get(b"Contents")
        .ok()
        .and_then(|obj| parsed.dereference(obj).ok())
        .and_then(|(_, obj)| obj.as_str().ok())
        .map(<[u8]>::to_vec);

    let (byte_range_valid, covers_whole_document) =
        validate_byte_range(document, byte_range, contents.as_deref(), &mut notes);

    let mut result = VerifiedSignature {
        field_name,
        filter,
        sub_filter,
        claimed_name,
        reason,
        location,
        signing_time: claimed_time,
        algorithm: "unknown".to_owned(),
        byte_range,
        byte_range_valid,
        covers_whole_document,
        integrity_valid: false,
        chain_valid: false,
        trusted_by_root: false,
        chain_subjects: Vec::new(),
        certificate: None,
        notes,
    };

    let (Some(br), Some(raw_cms)) = (byte_range, contents) else {
        result
            .notes
            .push("Lipsesc câmpurile /ByteRange sau /Contents.".to_owned());
        return result;
    };
    if !byte_range_valid {
        return result;
    }

    let cms = match parse_cms_signed_data(&raw_cms) {
        Ok(parsed_cms) => parsed_cms,
        Err(error) => {
            result
                .notes
                .push(format!("Structură CMS invalidă: {error}"));
            return result;
        }
    };

    populate_cms_verification(&mut result, &cms, document, br, trusted_roots);
    result
}

fn populate_cms_verification(
    result: &mut VerifiedSignature,
    cms: &crate::sign::cms::ParsedCms,
    document: &[u8],
    br: [usize; 4],
    trusted_roots: &[Certificate],
) {
    if let Some(st) = cms.signing_time.clone() {
        result.signing_time = Some(st);
    }
    result.algorithm = format!(
        "{} ({})",
        oid_label(&cms.signature_oid),
        oid_label(&cms.digest_oid)
    );

    let Some(leaf_index) = find_signer_cert_index(
        &cms.certs,
        cms.signer_issuer_der.as_deref(),
        cms.signer_serial_der.as_deref(),
    ) else {
        result
            .notes
            .push("Certificatul semnatarului lipsește din pachetul CMS.".to_owned());
        return;
    };

    let leaf_cert = &cms.certs[leaf_index];
    let leaf_der = &cms.certs_der[leaf_index];
    let summary = summarize_certificate(leaf_cert, leaf_der);
    result.certificate = Some(summary.clone());

    let range1 = &document[br[0]..br[0] + br[1]];
    let range2 = &document[br[2]..br[2] + br[3]];
    result.integrity_valid =
        verify_cms_integrity(cms, leaf_cert, range1, range2, &mut result.notes);

    let (chain_valid, trusted_by_root, chain_subjects) =
        validate_certificate_chain(leaf_cert, &cms.certs, trusted_roots, &mut result.notes);
    result.chain_valid = chain_valid;
    result.trusted_by_root = trusted_by_root;
    result.chain_subjects = chain_subjects;

    if !result.covers_whole_document {
        result
            .notes
            .push("Au fost adăugate modificări incrementale după această semnătură.".to_owned());
    }
    if summary.is_self_signed && !trusted_by_root {
        result
            .notes
            .push("Certificat auto-semnat (nevalidat de o autoritate CA externă).".to_owned());
    }
}

fn validate_byte_range(
    document: &[u8],
    byte_range: Option<[usize; 4]>,
    contents: Option<&[u8]>,
    notes: &mut Vec<String>,
) -> (bool, bool) {
    let Some([o1, l1, o2, l2]) = byte_range else {
        notes.push("Lipsește /ByteRange valid.".to_owned());
        return (false, false);
    };
    let Some(end1) = o1.checked_add(l1) else {
        notes.push("Depășire aritmetică în /ByteRange.".to_owned());
        return (false, false);
    };
    let Some(end2) = o2.checked_add(l2) else {
        notes.push("Depășire aritmetică în /ByteRange.".to_owned());
        return (false, false);
    };
    if o1 != 0 || end1 >= o2 || end2 > document.len() {
        notes.push("Offset-urile /ByteRange sunt în afara limitelor documentului.".to_owned());
        return (false, false);
    }
    let gap = &document[end1..o2];
    if gap.first() != Some(&b'<') || gap.last() != Some(&b'>') {
        notes.push("Intervalul omis de /ByteRange nu încadrează exact /Contents <hex>.".to_owned());
        return (false, false);
    }
    if let Some(expected_contents) = contents
        && decode_hex_bytes(&gap[1..gap.len() - 1]).as_deref() != Some(expected_contents)
    {
        notes.push(
            "Conținutul /Contents din /ByteRange nu corespunde dicționarului de semnătură."
                .to_owned(),
        );
        return (false, false);
    }
    let trailing = &document[end2..];
    let covers_whole = trailing.iter().all(u8::is_ascii_whitespace);
    (true, covers_whole)
}

fn verify_cms_integrity(
    cms: &crate::sign::cms::ParsedCms,
    leaf_cert: &Certificate,
    range1: &[u8],
    range2: &[u8],
    notes: &mut Vec<String>,
) -> bool {
    let Some(actual_digest) = compute_digest(&cms.digest_oid, &[range1, range2]) else {
        notes.push("Algoritm de hash nesuportat în semnătură.".to_owned());
        return false;
    };

    if let Some(attrs_content) = &cms.signed_attrs_content {
        let Some(expected_digest) = &cms.message_digest else {
            notes.push("Atributul messageDigest lipsește din SignedAttributes.".to_owned());
            return false;
        };
        if expected_digest != &actual_digest {
            notes.push(
                "Hash-ul documentului nu corespunde (fișierul a fost modificat după semnare)."
                    .to_owned(),
            );
            return false;
        }
        let attrs_der = der_tlv(0x31, attrs_content);
        let sig_ok = verify_signature_with_cert(
            leaf_cert,
            &cms.signature_oid,
            &attrs_der,
            &cms.signature_bytes,
        ) || verify_signature_with_cert(
            leaf_cert,
            &cms.digest_oid,
            &attrs_der,
            &cms.signature_bytes,
        );
        if !sig_ok {
            notes.push(
                "Verificarea criptografică a semnăturii peste SignedAttributes a eșuat.".to_owned(),
            );
        }
        sig_ok
    } else {
        let mut combined = Vec::with_capacity(range1.len() + range2.len());
        combined.extend_from_slice(range1);
        combined.extend_from_slice(range2);
        let sig_ok = verify_signature_with_cert(
            leaf_cert,
            &cms.signature_oid,
            &combined,
            &cms.signature_bytes,
        );
        if !sig_ok {
            notes.push("Verificarea criptografică directă a semnăturii a eșuat.".to_owned());
        }
        sig_ok
    }
}

fn validate_certificate_chain(
    leaf: &Certificate,
    embedded: &[Certificate],
    trusted_roots: &[Certificate],
    notes: &mut Vec<String>,
) -> (bool, bool, Vec<String>) {
    let mut chain_subjects = vec![leaf.tbs_certificate().subject().to_string()];
    let mut current = leaf;
    let mut seen_subjects = BTreeSet::new();
    seen_subjects.insert(leaf.tbs_certificate().subject().to_string());

    for _ in 0..8 {
        let is_self_issued =
            current.tbs_certificate().issuer() == current.tbs_certificate().subject();

        // Check if current itself is directly in trusted_roots.
        if trusted_roots.iter().any(|root| root == current) {
            notes.push(
                "Lanțul X.509 se termină într-un certificat rădăcină de încredere furnizat."
                    .to_owned(),
            );
            return (true, true, chain_subjects);
        }

        // Try to find a signing parent in trusted_roots first.
        if let Some(root) = find_valid_issuer(current, trusted_roots) {
            if !is_self_issued {
                chain_subjects.push(root.tbs_certificate().subject().to_string());
            }
            notes.push(
                "Lanțul X.509 este validat criptografic față de CA rădăcină furnizată.".to_owned(),
            );
            return (true, true, chain_subjects);
        }

        if is_self_issued {
            let self_ok = verify_certificate_issued_by(current, current);
            if !self_ok {
                notes.push("Auto-semnătura certificatului este invalidă.".to_owned());
            }
            return (self_ok, false, chain_subjects);
        }

        // Walk to an embedded intermediate CA.
        let Some(parent) = find_valid_issuer(current, embedded) else {
            notes.push(
                "Lanțul X.509 este incomplet: certificatul emitentului nu a fost găsit.".to_owned(),
            );
            return (false, false, chain_subjects);
        };
        let parent_subject = parent.tbs_certificate().subject().to_string();
        if !seen_subjects.insert(parent_subject.clone()) {
            notes.push("Ciclu detectat în lanțul de certificate.".to_owned());
            return (false, false, chain_subjects);
        }
        chain_subjects.push(parent_subject);
        current = parent;
    }

    notes.push("Lanțul de certificate depășește adâncimea maximă admisă.".to_owned());
    (false, false, chain_subjects)
}

fn find_valid_issuer<'a>(child: &Certificate, pool: &'a [Certificate]) -> Option<&'a Certificate> {
    let expected_issuer = child.tbs_certificate().issuer();
    pool.iter().find(|candidate| {
        if candidate.tbs_certificate().subject() != expected_issuer {
            return false;
        }
        if !is_ca_certificate(candidate) {
            return false;
        }
        verify_certificate_issued_by(child, candidate)
    })
}

fn is_ca_certificate(cert: &Certificate) -> bool {
    match cert.tbs_certificate().get_extension::<BasicConstraints>() {
        Ok(Some((_, bc))) => bc.ca,
        Ok(None) => cert.tbs_certificate().version() == x509_cert::certificate::Version::V1,
        Err(_) => false,
    }
}

fn find_signer_cert_index(
    certs: &[Certificate],
    issuer_der: Option<&[u8]>,
    serial_der: Option<&[u8]>,
) -> Option<usize> {
    if let (Some(want_issuer), Some(want_serial)) = (issuer_der, serial_der)
        && let Some(pos) = certs.iter().position(|cert| {
            cert.tbs_certificate().issuer().to_der().ok().as_deref() == Some(want_issuer)
                && cert
                    .tbs_certificate()
                    .serial_number()
                    .to_der()
                    .ok()
                    .as_deref()
                    == Some(want_serial)
        })
    {
        return Some(pos);
    }
    (!certs.is_empty()).then_some(0)
}

fn summarize_certificate(cert: &Certificate, der_bytes: &[u8]) -> CertificateSummary {
    let tbs = cert.tbs_certificate();
    let subject = tbs.subject().to_string();
    let issuer = tbs.issuer().to_string();
    let is_self_signed = tbs.subject() == tbs.issuer() && verify_certificate_issued_by(cert, cert);
    let serial_hex = tbs
        .serial_number()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    let validity = tbs.validity();
    CertificateSummary {
        subject,
        issuer,
        serial_hex,
        not_before: validity.not_before.to_string(),
        not_after: validity.not_after.to_string(),
        sha256_fingerprint: sha256_hex(der_bytes),
        is_self_signed,
    }
}

fn parse_byte_range(doc: &Document, sig_dict: &Dictionary) -> Option<[usize; 4]> {
    let raw = sig_dict.get(b"ByteRange").ok()?;
    let (_, Object::Array(items)) = doc.dereference(raw).ok()? else {
        return None;
    };
    if items.len() != 4 {
        return None;
    }
    let mut vals = [0_usize; 4];
    for (i, item) in items.iter().enumerate() {
        let (_, resolved) = doc.dereference(item).ok()?;
        let n = resolved.as_i64().ok()?;
        vals[i] = usize::try_from(n).ok()?;
    }
    Some(vals)
}

fn read_pdf_string(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<String> {
    let raw = dict.get(key).ok()?;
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

fn decode_hex_bytes(hex: &[u8]) -> Option<Vec<u8>> {
    let nibbles: Vec<u8> = hex
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let mut out = Vec::with_capacity(nibbles.len().div_ceil(2));
    for pair in nibbles.chunks(2) {
        let hi = pair[0];
        let lo = pair.get(1).copied().unwrap_or(0);
        out.push((hi << 4) | lo);
    }
    Some(out)
}
