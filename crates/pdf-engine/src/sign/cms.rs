use der::pem::LineEnding;
use der::{Decode, Encode, EncodePem};
use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{
    DerSignature as P256DerSignature, SigningKey as P256SigningKey,
    VerifyingKey as P256VerifyingKey,
};
use pkcs8::DecodePrivateKey;
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::pkcs1v15::{
    Signature as RsaSignature, SigningKey as RsaSigningKey, VerifyingKey as RsaVerifyingKey,
};
use rsa::signature::SignatureEncoding as _;
use rsa::{PrivateKey as RsaPrivateKey, PublicKey as RsaPublicKey};
use sha2::{Digest, Sha256, Sha384, Sha512};
use time::OffsetDateTime;
use x509_cert::Certificate;

use crate::{Error, Result};

// Standard ASN.1 Object Identifiers (DER value bytes without tag/length)
pub(crate) const OID_DATA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01]; // 1.2.840.113549.1.7.1
pub(crate) const OID_SIGNED_DATA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x02]; // 1.2.840.113549.1.7.2
pub(crate) const OID_CONTENT_TYPE: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x03]; // 1.2.840.113549.1.9.3
pub(crate) const OID_MESSAGE_DIGEST: &[u8] =
    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x04]; // 1.2.840.113549.1.9.4
pub(crate) const OID_SIGNING_TIME: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x05]; // 1.2.840.113549.1.9.5

pub(crate) const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01]; // 2.16.840.1.101.3.4.2.1
pub(crate) const OID_SHA384: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02]; // 2.16.840.1.101.3.4.2.2
pub(crate) const OID_SHA512: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03]; // 2.16.840.1.101.3.4.2.3

pub(crate) const OID_RSA_ENCRYPTION: &[u8] =
    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01]; // 1.2.840.113549.1.1.1
pub(crate) const OID_SHA256_WITH_RSA: &[u8] =
    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B]; // 1.2.840.113549.1.1.11
pub(crate) const OID_SHA384_WITH_RSA: &[u8] =
    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0C]; // 1.2.840.113549.1.1.12
pub(crate) const OID_SHA512_WITH_RSA: &[u8] =
    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0D]; // 1.2.840.113549.1.1.13

pub(crate) const OID_EC_PUBLIC_KEY: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01]; // 1.2.840.10045.2.1
pub(crate) const OID_PRIME256V1: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07]; // 1.2.840.10045.3.1.7
pub(crate) const OID_ECDSA_WITH_SHA256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02]; // 1.2.840.10045.4.3.2

const OID_COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03]; // 2.5.4.3
const OID_ORGANIZATION: &[u8] = &[0x55, 0x04, 0x0A]; // 2.5.4.10
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1D, 0x0F]; // 2.5.29.15
const OID_BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1D, 0x13]; // 2.5.29.19

pub(crate) enum SigningKeyKind {
    P256(P256SigningKey),
    Rsa(Box<RsaPrivateKey>),
}

impl SigningKeyKind {
    pub(crate) fn algorithm_name(&self) -> &'static str {
        match self {
            Self::P256(_) => "ECDSA-P256-SHA256",
            Self::Rsa(_) => "RSA-PKCS1v15-SHA256",
        }
    }

    fn sign_bytes(&self, payload: &[u8]) -> (Vec<u8>, Vec<u8>) {
        match self {
            Self::P256(key) => {
                let sig: P256DerSignature = key.sign(payload);
                let alg_id = der_seq(&[der_oid(OID_ECDSA_WITH_SHA256)]);
                (alg_id, sig.as_bytes().to_vec())
            }
            Self::Rsa(key) => {
                let signing_key = RsaSigningKey::<Sha256>::new((**key).clone());
                let sig: RsaSignature = signing_key.sign(payload);
                let alg_id = der_seq(&[der_oid(OID_SHA256_WITH_RSA), der_null()]);
                (alg_id, sig.to_vec())
            }
        }
    }
}

pub(crate) struct SigningCredentials {
    pub(crate) key: SigningKeyKind,
    pub(crate) certs: Vec<Certificate>,
    pub(crate) certs_der: Vec<Vec<u8>>,
    pub(crate) generated_cert_pem: Option<String>,
}

/// Generate a fresh ephemeral self-signed ECDSA P-256 X.509 v3 certificate locally.
pub(crate) fn generate_self_signed_p256(
    common_name: &str,
    organization: Option<&str>,
    signing_time: OffsetDateTime,
) -> Result<SigningCredentials> {
    let mut secret_bytes = [0_u8; 32];
    getrandom::fill(&mut secret_bytes).map_err(|error| Error::InvalidSignature {
        reason: format!("CSPRNG failed while generating signing key: {error}"),
    })?;
    let key = P256SigningKey::from_bytes(&secret_bytes.into()).map_err(|error| {
        Error::InvalidSignature {
            reason: format!("could not derive P-256 signing key: {error}"),
        }
    })?;

    let mut serial = [0_u8; 16];
    getrandom::fill(&mut serial).map_err(|error| Error::InvalidSignature {
        reason: format!("CSPRNG failed while generating serial number: {error}"),
    })?;
    serial[0] = (serial[0] & 0x7F) | 0x01; // positive non-zero DER INTEGER

    let pub_point = key.verifying_key().to_sec1_point(false);
    let spki = der_seq(&[
        der_seq(&[der_oid(OID_EC_PUBLIC_KEY), der_oid(OID_PRIME256V1)]),
        der_bit_string(pub_point.as_bytes()),
    ]);

    let name_der = build_x509_name(common_name, organization);
    let not_before = signing_time - time::Duration::minutes(5);
    let not_after = signing_time + time::Duration::days(365);
    let validity = der_seq(&[der_x509_time(not_before)?, der_x509_time(not_after)?]);
    let sig_alg = der_seq(&[der_oid(OID_ECDSA_WITH_SHA256)]);

    // X.509 v3 extensions: BasicConstraints (CA:FALSE) + KeyUsage (digitalSignature | contentCommitment)
    let ext_bc = der_seq(&[
        der_oid(OID_BASIC_CONSTRAINTS),
        der_bool(true),
        der_octet_string(&der_seq(&[])),
    ]);
    // KeyUsage BIT STRING: bits 0 (digitalSignature) and 1 (nonRepudiation) -> 0xC0 with 6 unused bits
    let key_usage_bits = der_tlv(0x03, &[0x06, 0xC0]);
    let ext_ku = der_seq(&[
        der_oid(OID_KEY_USAGE),
        der_bool(true),
        der_octet_string(&key_usage_bits),
    ]);
    let extensions = der_ctx_explicit(3, &der_seq(&[ext_bc, ext_ku]));

    let tbs_der = der_seq(&[
        der_ctx_explicit(0, &der_int_u64(2)), // v3
        der_int_bytes(&serial),
        sig_alg.clone(),
        name_der.clone(),
        validity,
        name_der,
        spki,
        extensions,
    ]);

    let cert_sig: P256DerSignature = key.sign(&tbs_der);
    let cert_der = der_seq(&[tbs_der, sig_alg, der_bit_string(cert_sig.as_bytes())]);

    let cert = Certificate::from_der(&cert_der).map_err(|error| Error::InvalidSignature {
        reason: format!("generated X.509 certificate failed DER validation: {error}"),
    })?;
    let pem = cert
        .to_pem(LineEnding::LF)
        .map_err(|error| Error::InvalidSignature {
            reason: format!("failed to encode certificate PEM: {error}"),
        })?;

    Ok(SigningCredentials {
        key: SigningKeyKind::P256(key),
        certs: vec![cert],
        certs_der: vec![cert_der],
        generated_cert_pem: Some(pem),
    })
}

/// Parse user-supplied PEM private key (ECDSA P-256 or RSA) and PEM certificate chain.
pub(crate) fn load_pem_credentials(
    private_key_pem: &str,
    certificate_pem: &str,
) -> Result<SigningCredentials> {
    let certs = Certificate::load_pem_chain(certificate_pem.as_bytes()).map_err(|error| {
        Error::InvalidSignature {
            reason: format!("invalid X.509 certificate PEM: {error}"),
        }
    })?;
    if certs.is_empty() {
        return Err(Error::InvalidSignature {
            reason: "certificate PEM contains no certificates".to_owned(),
        });
    }
    let certs_der = certs
        .iter()
        .map(|cert| {
            cert.to_der().map_err(|error| Error::InvalidSignature {
                reason: format!("failed to re-encode certificate DER: {error}"),
            })
        })
        .collect::<Result<Vec<_>>>()?;

    let key = parse_private_key_pem(private_key_pem)?;
    verify_key_matches_certificate(&key, &certs[0])?;

    Ok(SigningCredentials {
        key,
        certs,
        certs_der,
        generated_cert_pem: None,
    })
}

fn parse_private_key_pem(pem: &str) -> Result<SigningKeyKind> {
    if let Ok(key) = P256SigningKey::from_pkcs8_pem(pem) {
        return Ok(SigningKeyKind::P256(key));
    }
    if let Ok(secret) = p256::SecretKey::from_sec1_pem(pem) {
        return Ok(SigningKeyKind::P256(P256SigningKey::from(secret)));
    }
    if let Ok(rsa_key) = RsaPrivateKey::from_pkcs8_pem(pem) {
        return Ok(SigningKeyKind::Rsa(Box::new(rsa_key)));
    }
    if let Ok(rsa_key) = RsaPrivateKey::from_pkcs1_pem(pem) {
        return Ok(SigningKeyKind::Rsa(Box::new(rsa_key)));
    }
    Err(Error::InvalidSignature {
        reason: "private key PEM must be an unencrypted ECDSA P-256 (PKCS#8/SEC1) or RSA (PKCS#8/PKCS#1) key".to_owned(),
    })
}

fn verify_key_matches_certificate(key: &SigningKeyKind, cert: &Certificate) -> Result<()> {
    let challenge = b"wasm-pdf-key-cert-binding-check";
    let (alg_der, sig_bytes) = key.sign_bytes(challenge);
    let alg_oid = parse_algorithm_oid(&alg_der).ok_or_else(|| Error::InvalidSignature {
        reason: "internal signature algorithm mismatch".to_owned(),
    })?;
    if !verify_signature_with_cert(cert, alg_oid, challenge, &sig_bytes) {
        return Err(Error::InvalidSignature {
            reason: "private key does not match the leaf certificate's public key".to_owned(),
        });
    }
    Ok(())
}

/// Build an RFC 5652 detached CMS `ContentInfo(SignedData)` DER blob for PDF `/Contents`.
pub(crate) fn build_cms_detached_signature(
    document_sha256: &[u8; 32],
    creds: &SigningCredentials,
    signing_time: OffsetDateTime,
) -> Result<Vec<u8>> {
    let leaf = &creds.certs[0];
    let issuer_der =
        leaf.tbs_certificate()
            .issuer()
            .to_der()
            .map_err(|error| Error::InvalidSignature {
                reason: format!("failed to encode leaf issuer DER: {error}"),
            })?;
    let serial_der = leaf
        .tbs_certificate()
        .serial_number()
        .to_der()
        .map_err(|error| Error::InvalidSignature {
            reason: format!("failed to encode leaf serial DER: {error}"),
        })?;

    let sha256_alg = der_seq(&[der_oid(OID_SHA256), der_null()]);

    // SignedAttributes (RFC 5652 §5.3 & §5.4): contentType, signingTime, messageDigest
    let content_type_attr = der_seq(&[der_oid(OID_CONTENT_TYPE), der_set(&[der_oid(OID_DATA)])]);
    let signing_time_attr = der_seq(&[
        der_oid(OID_SIGNING_TIME),
        der_set(&[der_x509_time(signing_time)?]),
    ]);
    let message_digest_attr = der_seq(&[
        der_oid(OID_MESSAGE_DIGEST),
        der_set(&[der_octet_string(document_sha256)]),
    ]);

    // DER SET OF must sort items lexicographically; hash & sign over EXPLICIT SET (0x31).
    let mut attr_items = [content_type_attr, signing_time_attr, message_digest_attr];
    attr_items.sort();
    let signed_attrs_content: Vec<u8> = attr_items.concat();
    let signed_attrs_for_signing = der_tlv(0x31, &signed_attrs_content);
    let signed_attrs_implicit = der_tlv(0xA0, &signed_attrs_content);

    let (sig_alg_der, sig_bytes) = creds.key.sign_bytes(&signed_attrs_for_signing);

    let signer_info = der_seq(&[
        der_int_u64(1),                     // CMSVersion v1
        der_seq(&[issuer_der, serial_der]), // IssuerAndSerialNumber
        sha256_alg.clone(),                 // digestAlgorithm
        signed_attrs_implicit,              // [0] IMPLICIT SignedAttributes
        sig_alg_der,                        // signatureAlgorithm
        der_octet_string(&sig_bytes),       // signature
    ]);

    let certs_concat: Vec<u8> = creds.certs_der.concat();
    let certs_implicit = der_tlv(0xA0, &certs_concat);

    let signed_data = der_seq(&[
        der_int_u64(1),                // version = 1
        der_set(&[sha256_alg]),        // digestAlgorithms
        der_seq(&[der_oid(OID_DATA)]), // encapContentInfo (detached)
        certs_implicit,                // [0] IMPLICIT CertificateSet
        der_set(&[signer_info]),       // signerInfos
    ]);

    Ok(der_seq(&[
        der_oid(OID_SIGNED_DATA),
        der_ctx_explicit(0, &signed_data),
    ]))
}

/// Parsed subset of an RFC 5652 CMS `SignedData` structure needed for PDF signature verification.
pub(crate) struct ParsedCms {
    pub(crate) certs: Vec<Certificate>,
    pub(crate) certs_der: Vec<Vec<u8>>,
    pub(crate) signer_issuer_der: Option<Vec<u8>>,
    pub(crate) signer_serial_der: Option<Vec<u8>>,
    pub(crate) digest_oid: Vec<u8>,
    pub(crate) signature_oid: Vec<u8>,
    pub(crate) signature_bytes: Vec<u8>,
    pub(crate) signed_attrs_content: Option<Vec<u8>>,
    pub(crate) message_digest: Option<Vec<u8>>,
    pub(crate) signing_time: Option<String>,
}

pub(crate) fn parse_cms_signed_data(raw_padded: &[u8]) -> Result<ParsedCms> {
    let (ci_tlv, _) = parse_tlv(raw_padded).ok_or_else(|| Error::VerificationFailed {
        reason: "signature /Contents is not valid ASN.1 DER".to_owned(),
    })?;
    if ci_tlv.tag != 0x30 {
        return Err(Error::VerificationFailed {
            reason: "CMS ContentInfo must be an ASN.1 SEQUENCE".to_owned(),
        });
    }
    let ci_children = parse_children(ci_tlv.value)?;
    if ci_children.len() < 2
        || ci_children[0].tag != 0x06
        || ci_children[0].value != OID_SIGNED_DATA
        || ci_children[1].tag != 0xA0
    {
        return Err(Error::VerificationFailed {
            reason: "CMS ContentInfo does not contain id-signedData".to_owned(),
        });
    }

    let (signed_data_tlv, _) =
        parse_tlv(ci_children[1].value).ok_or_else(|| Error::VerificationFailed {
            reason: "invalid SignedData envelope".to_owned(),
        })?;
    if signed_data_tlv.tag != 0x30 {
        return Err(Error::VerificationFailed {
            reason: "CMS SignedData must be an ASN.1 SEQUENCE".to_owned(),
        });
    }
    let sd_children = parse_children(signed_data_tlv.value)?;
    if sd_children.len() < 4 {
        return Err(Error::VerificationFailed {
            reason: "CMS SignedData is missing required fields".to_owned(),
        });
    }

    let mut certs = Vec::new();
    let mut certs_der = Vec::new();
    let mut signer_infos_node = None;

    for child in &sd_children[3..] {
        match child.tag {
            0xA0 => {
                // [0] IMPLICIT CertificateSet
                let mut rest = child.value;
                while !rest.is_empty() {
                    let Some((cert_tlv, next)) = parse_tlv(rest) else {
                        break;
                    };
                    if cert_tlv.tag == 0x30
                        && let Ok(cert) = Certificate::from_der(cert_tlv.raw)
                    {
                        certs.push(cert);
                        certs_der.push(cert_tlv.raw.to_vec());
                    }
                    rest = next;
                }
            }
            0x31 => signer_infos_node = Some(child.value),
            _ => {}
        }
    }

    let si_set = signer_infos_node.ok_or_else(|| Error::VerificationFailed {
        reason: "CMS SignedData contains no SignerInfos".to_owned(),
    })?;
    let (signer_info_tlv, _) = parse_tlv(si_set).ok_or_else(|| Error::VerificationFailed {
        reason: "CMS SignerInfos set is empty".to_owned(),
    })?;
    parse_signer_info(signer_info_tlv.value, certs, certs_der)
}

fn parse_signer_info(
    si_body: &[u8],
    certs: Vec<Certificate>,
    certs_der: Vec<Vec<u8>>,
) -> Result<ParsedCms> {
    let fields = parse_children(si_body)?;
    if fields.len() < 5 {
        return Err(Error::VerificationFailed {
            reason: "CMS SignerInfo is truncated".to_owned(),
        });
    }

    // fields[0] = version, fields[1] = sid, fields[2] = digestAlgorithm
    let (signer_issuer_der, signer_serial_der) = if fields[1].tag == 0x30 {
        let sid_parts = parse_children(fields[1].value)?;
        if sid_parts.len() == 2 {
            (
                Some(sid_parts[0].raw.to_vec()),
                Some(sid_parts[1].raw.to_vec()),
            )
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let digest_oid = parse_algorithm_oid(fields[2].raw)
        .ok_or_else(|| Error::VerificationFailed {
            reason: "missing digestAlgorithm OID in SignerInfo".to_owned(),
        })?
        .to_vec();

    let mut idx = 3_usize;
    let mut signed_attrs_content = None;
    let mut message_digest = None;
    let mut signing_time = None;
    if idx < fields.len() && fields[idx].tag == 0xA0 {
        signed_attrs_content = Some(fields[idx].value.to_vec());
        extract_signed_attrs(fields[idx].value, &mut message_digest, &mut signing_time);
        idx += 1;
    }

    if idx + 1 >= fields.len() {
        return Err(Error::VerificationFailed {
            reason: "CMS SignerInfo is missing signatureAlgorithm or signature".to_owned(),
        });
    }
    let signature_oid = parse_algorithm_oid(fields[idx].raw)
        .ok_or_else(|| Error::VerificationFailed {
            reason: "missing signatureAlgorithm OID in SignerInfo".to_owned(),
        })?
        .to_vec();
    if fields[idx + 1].tag != 0x04 {
        return Err(Error::VerificationFailed {
            reason: "CMS SignerInfo signature must be an OCTET STRING".to_owned(),
        });
    }
    let signature_bytes = fields[idx + 1].value.to_vec();

    Ok(ParsedCms {
        certs,
        certs_der,
        signer_issuer_der,
        signer_serial_der,
        digest_oid,
        signature_oid,
        signature_bytes,
        signed_attrs_content,
        message_digest,
        signing_time,
    })
}

fn extract_signed_attrs(
    bytes: &[u8],
    message_digest: &mut Option<Vec<u8>>,
    signing_time: &mut Option<String>,
) {
    let Ok(attrs) = parse_children(bytes) else {
        return;
    };
    for attr in attrs {
        if attr.tag != 0x30 {
            continue;
        }
        let Ok(parts) = parse_children(attr.value) else {
            continue;
        };
        if parts.len() < 2 || parts[0].tag != 0x06 || parts[1].tag != 0x31 {
            continue;
        }
        let Some((val, _)) = parse_tlv(parts[1].value) else {
            continue;
        };
        if parts[0].value == OID_MESSAGE_DIGEST && val.tag == 0x04 {
            *message_digest = Some(val.value.to_vec());
        } else if parts[0].value == OID_SIGNING_TIME && (val.tag == 0x17 || val.tag == 0x18) {
            *signing_time = std::str::from_utf8(val.value).ok().map(str::to_owned);
        }
    }
}

/// Compute hash of PDF byte ranges according to CMS `digestAlgorithm` OID.
pub(crate) fn compute_digest(oid: &[u8], chunks: &[&[u8]]) -> Option<Vec<u8>> {
    if oid == OID_SHA256 {
        let mut h = Sha256::new();
        for chunk in chunks {
            h.update(chunk);
        }
        Some(h.finalize().to_vec())
    } else if oid == OID_SHA384 {
        let mut h = Sha384::new();
        for chunk in chunks {
            h.update(chunk);
        }
        Some(h.finalize().to_vec())
    } else if oid == OID_SHA512 {
        let mut h = Sha512::new();
        for chunk in chunks {
            h.update(chunk);
        }
        Some(h.finalize().to_vec())
    } else {
        None
    }
}

/// Verify a cryptographic signature (CMS `SignerInfo` or X.509 `TBSCertificate`) using a certificate's public key.
pub(crate) fn verify_signature_with_cert(
    cert: &Certificate,
    sig_or_digest_oid: &[u8],
    message: &[u8],
    signature_bytes: &[u8],
) -> bool {
    let spki = cert.tbs_certificate().subject_public_key_info();
    let Ok(spki_der) = spki.to_der() else {
        return false;
    };
    let pub_key_bytes = spki.subject_public_key.raw_bytes();

    // ECDSA P-256 verification
    if let Ok(verifying_key) = P256VerifyingKey::from_sec1_bytes(pub_key_bytes)
        && (sig_or_digest_oid == OID_ECDSA_WITH_SHA256
            || sig_or_digest_oid == OID_EC_PUBLIC_KEY
            || sig_or_digest_oid == OID_SHA256)
        && let Ok(der_sig) = P256DerSignature::from_bytes(signature_bytes)
    {
        return verifying_key.verify(message, &der_sig).is_ok();
    }

    // RSA PKCS#1 v1.5 verification (SHA-256 / SHA-384 / SHA-512)
    let rsa_pub = RsaPublicKey::from_pkcs1_der(pub_key_bytes)
        .or_else(|_| pkcs8::DecodePublicKey::from_public_key_der(&spki_der));
    if let Ok(rsa_key) = rsa_pub
        && let Ok(rsa_sig) = RsaSignature::try_from(signature_bytes)
    {
        if sig_or_digest_oid == OID_SHA256_WITH_RSA
            || sig_or_digest_oid == OID_RSA_ENCRYPTION
            || sig_or_digest_oid == OID_SHA256
        {
            return RsaVerifyingKey::<Sha256>::new(rsa_key)
                .verify(message, &rsa_sig)
                .is_ok();
        }
        if sig_or_digest_oid == OID_SHA384_WITH_RSA || sig_or_digest_oid == OID_SHA384 {
            return RsaVerifyingKey::<Sha384>::new(rsa_key)
                .verify(message, &rsa_sig)
                .is_ok();
        }
        if sig_or_digest_oid == OID_SHA512_WITH_RSA || sig_or_digest_oid == OID_SHA512 {
            return RsaVerifyingKey::<Sha512>::new(rsa_key)
                .verify(message, &rsa_sig)
                .is_ok();
        }
    }

    false
}

/// Verify that `child` certificate was cryptographically signed by `issuer` certificate.
pub(crate) fn verify_certificate_issued_by(child: &Certificate, issuer: &Certificate) -> bool {
    let Ok(tbs_der) = child.tbs_certificate().to_der() else {
        return false;
    };
    let Ok(alg_der) = child.signature_algorithm().to_der() else {
        return false;
    };
    let Some(alg_oid) = parse_algorithm_oid(&alg_der) else {
        return false;
    };
    verify_signature_with_cert(issuer, alg_oid, &tbs_der, child.signature().raw_bytes())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02X}");
    }
    out
}

pub(crate) fn oid_label(oid: &[u8]) -> &'static str {
    if oid == OID_ECDSA_WITH_SHA256 || oid == OID_EC_PUBLIC_KEY {
        "ECDSA-P256-SHA256"
    } else if oid == OID_SHA256_WITH_RSA || oid == OID_RSA_ENCRYPTION {
        "RSA-SHA256"
    } else if oid == OID_SHA384_WITH_RSA {
        "RSA-SHA384"
    } else if oid == OID_SHA512_WITH_RSA {
        "RSA-SHA512"
    } else if oid == OID_SHA256 {
        "SHA-256"
    } else if oid == OID_SHA384 {
        "SHA-384"
    } else if oid == OID_SHA512 {
        "SHA-512"
    } else {
        "other"
    }
}

// --- Minimal strict ASN.1 DER encoder & TLV parser ---

#[derive(Clone, Copy)]
struct Tlv<'a> {
    tag: u8,
    value: &'a [u8],
    raw: &'a [u8],
}

fn parse_tlv(input: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
    if input.len() < 2 {
        return None;
    }
    let tag = input[0];
    let len_byte = input[1];
    let (value_len, header_len) = if len_byte & 0x80 == 0 {
        (usize::from(len_byte), 2_usize)
    } else {
        let count = usize::from(len_byte & 0x7F);
        if count == 0 || count > 4 || input.len() < 2 + count {
            return None;
        }
        let mut len = 0_usize;
        for &b in &input[2..2 + count] {
            len = (len << 8) | usize::from(b);
        }
        (len, 2 + count)
    };
    let end = header_len.checked_add(value_len)?;
    if end > input.len() {
        return None;
    }
    Some((
        Tlv {
            tag,
            value: &input[header_len..end],
            raw: &input[..end],
        },
        &input[end..],
    ))
}

fn parse_children(mut bytes: &[u8]) -> Result<Vec<Tlv<'_>>> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let (tlv, rest) = parse_tlv(bytes).ok_or_else(|| Error::VerificationFailed {
            reason: "malformed ASN.1 DER element".to_owned(),
        })?;
        out.push(tlv);
        bytes = rest;
    }
    Ok(out)
}

fn parse_algorithm_oid(alg_seq_der: &[u8]) -> Option<&[u8]> {
    let (seq, _) = parse_tlv(alg_seq_der)?;
    if seq.tag != 0x30 {
        return None;
    }
    let (oid, _) = parse_tlv(seq.value)?;
    (oid.tag == 0x06).then_some(oid.value)
}

fn build_x509_name(common_name: &str, organization: Option<&str>) -> Vec<u8> {
    let mut rdns = Vec::new();
    if let Some(org) = organization
        && !org.trim().is_empty()
    {
        rdns.push(der_set(&[der_seq(&[
            der_oid(OID_ORGANIZATION),
            der_utf8_string(org.trim()),
        ])]));
    }
    rdns.push(der_set(&[der_seq(&[
        der_oid(OID_COMMON_NAME),
        der_utf8_string(common_name.trim()),
    ])]));
    der_seq(&rdns)
}

fn der_x509_time(dt: OffsetDateTime) -> Result<Vec<u8>> {
    let year = dt.year();
    let month = u8::from(dt.month());
    let day = dt.day();
    let hour = dt.hour();
    let minute = dt.minute();
    let second = dt.second();
    if (1950..=2049).contains(&year) {
        let s = format!(
            "{:02}{month:02}{day:02}{hour:02}{minute:02}{second:02}Z",
            year % 100
        );
        Ok(der_tlv(0x17, s.as_bytes()))
    } else if (2050..=9999).contains(&year) {
        let s = format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}Z");
        Ok(der_tlv(0x18, s.as_bytes()))
    } else {
        Err(Error::InvalidSignature {
            reason: format!("signing year {year} out of X.509 range"),
        })
    }
}

pub(crate) fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 6);
    out.push(tag);
    let len = content.len();
    if len < 128 {
        out.push(u8::try_from(len).unwrap_or(0));
    } else {
        let bytes = len.to_be_bytes();
        let first = bytes
            .iter()
            .position(|&b| b != 0)
            .unwrap_or(bytes.len() - 1);
        let slice = &bytes[first..];
        out.push(0x80 | u8::try_from(slice.len()).unwrap_or(0));
        out.extend_from_slice(slice);
    }
    out.extend_from_slice(content);
    out
}

fn der_seq(items: &[Vec<u8>]) -> Vec<u8> {
    der_tlv(0x30, &items.concat())
}

fn der_set(items: &[Vec<u8>]) -> Vec<u8> {
    let mut sorted = items.to_vec();
    sorted.sort();
    der_tlv(0x31, &sorted.concat())
}

fn der_oid(oid_value: &[u8]) -> Vec<u8> {
    der_tlv(0x06, oid_value)
}

fn der_null() -> Vec<u8> {
    vec![0x05, 0x00]
}

fn der_bool(value: bool) -> Vec<u8> {
    vec![0x01, 0x01, if value { 0xFF } else { 0x00 }]
}

fn der_int_u64(value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let first = bytes
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(bytes.len() - 1);
    der_int_bytes(&bytes[first..])
}

fn der_int_bytes(raw: &[u8]) -> Vec<u8> {
    let trimmed = raw
        .iter()
        .position(|&b| b != 0)
        .map_or(&raw[raw.len().saturating_sub(1)..], |pos| &raw[pos..]);
    let mut body = Vec::with_capacity(trimmed.len() + 1);
    if trimmed.first().is_some_and(|&b| b & 0x80 != 0) {
        body.push(0x00);
    }
    body.extend_from_slice(trimmed);
    der_tlv(0x02, &body)
}

fn der_octet_string(bytes: &[u8]) -> Vec<u8> {
    der_tlv(0x04, bytes)
}

fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(bytes.len() + 1);
    body.push(0x00); // zero unused bits
    body.extend_from_slice(bytes);
    der_tlv(0x03, &body)
}

fn der_utf8_string(text: &str) -> Vec<u8> {
    der_tlv(0x0C, text.as_bytes())
}

fn der_ctx_explicit(tag_num: u8, inner: &[u8]) -> Vec<u8> {
    der_tlv(0xA0 | tag_num, inner)
}
