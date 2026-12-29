use der::pem::LineEnding;
use der::{Decode, EncodePem};
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{DerSignature as P256DerSignature, SigningKey as P256SigningKey};
use pdf_engine::{
    Error, PdfRect, RenderOptions, SignOptions, VisibleSignatureStamp, render_pages, sign_pdf,
    verify_signatures,
};
use pkcs8::{EncodePrivateKey, EncodePublicKey};
use rsa::PrivateKey as RsaPrivateKey;
use rsa::pkcs1v15::{Signature as RsaSignature, SigningKey as RsaSigningKey};
use rsa::signature::SignatureEncoding as _;
use sha2::Sha256;
use x509_cert::Certificate;

fn sample_pdf(text: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let tree_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let content = Content {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 16.into()]),
            Operation::new("Td", vec![72.into(), 720.into()]),
            Operation::new("Tj", vec![Object::string_literal(text)]),
            Operation::new("ET", vec![]),
        ],
    };
    let content_id = doc.add_object(Stream::new(Dictionary::new(), content.encode().unwrap()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => tree_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => resources_id,
        "Contents" => content_id,
    });
    doc.objects.insert(
        tree_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => tree_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn signs_with_self_signed_p256_visible_stamp_and_detects_tampering() {
    let original = sample_pdf("Contract de prestari servicii 2026");

    let signed = sign_pdf(
        &original,
        &SignOptions {
            signer_name: "Ștefan Popescu".to_owned(),
            organization: Some("Firma Mea SRL".to_owned()),
            reason: Some("Aprobat legal".to_owned()),
            location: Some("București".to_owned()),
            visible_stamp: Some(VisibleSignatureStamp {
                page: 1,
                rectangle: PdfRect {
                    left: 340.0,
                    bottom: 60.0,
                    right: 550.0,
                    top: 135.0,
                },
            }),
            signing_time_unix: Some(1_767_000_000),
            ..SignOptions::default()
        },
    )
    .expect("self-signed P-256 signing should succeed");

    // Incremental update preserves original PDF bytes verbatim at the start.
    assert!(signed.signed_pdf.starts_with(&original));
    assert!(signed.generated_certificate_pem.is_some());
    assert_eq!(signed.algorithm, "ECDSA-P256-SHA256");

    // Rendered PDF with visible Romanian Unicode stamp renders cleanly via hayro.
    let rendered = render_pages(&signed.signed_pdf, &[], &RenderOptions::default())
        .expect("signed PDF should render");
    assert_eq!(rendered.len(), 1);
    assert!(rendered[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    // Verify without trusted roots: intact, self-signed, NOT trusted by external root.
    let report = verify_signatures(&signed.signed_pdf, None).expect("verify should succeed");
    assert_eq!(report.signature_count, 1);
    assert!(report.all_intact);
    let sig = &report.signatures[0];
    assert!(sig.byte_range_valid);
    assert!(sig.covers_whole_document);
    assert!(sig.integrity_valid);
    assert!(sig.chain_valid);
    assert!(!sig.trusted_by_root);
    assert_eq!(sig.claimed_name.as_deref(), Some("Ștefan Popescu"));
    assert_eq!(sig.reason.as_deref(), Some("Aprobat legal"));
    assert_eq!(sig.location.as_deref(), Some("București"));
    assert!(sig.certificate.as_ref().unwrap().is_self_signed);

    // Passing the generated cert explicitly as trusted root marks trusted_by_root = true.
    let trusted_report = verify_signatures(
        &signed.signed_pdf,
        signed.generated_certificate_pem.as_deref(),
    )
    .expect("verify with trusted root should succeed");
    assert!(trusted_report.signatures[0].trusted_by_root);

    // Tamper 1 byte inside the original document body -> digest mismatch detected!
    let mut tampered = signed.signed_pdf.clone();
    let idx = tampered
        .windows(b"Contract".len())
        .position(|w| w == b"Contract")
        .expect("find text");
    tampered[idx] = b'K';
    let tampered_report = verify_signatures(&tampered, None).expect("verify tampered");
    assert!(!tampered_report.all_intact);
    assert!(!tampered_report.signatures[0].integrity_valid);
}

#[test]
fn preserves_first_signature_across_sequential_incremental_signing() {
    let original = sample_pdf("Multi-party agreement");

    let first = sign_pdf(
        &original,
        &SignOptions {
            signer_name: "Alice".to_owned(),
            signing_time_unix: Some(1_767_000_000),
            ..SignOptions::default()
        },
    )
    .expect("first signature");

    let second = sign_pdf(
        &first.signed_pdf,
        &SignOptions {
            signer_name: "Bob".to_owned(),
            signing_time_unix: Some(1_767_000_600),
            ..SignOptions::default()
        },
    )
    .expect("second sequential signature");

    let report = verify_signatures(&second.signed_pdf, None).expect("verify multi-sig");
    assert_eq!(report.signature_count, 2);
    assert!(report.all_intact);

    let alice = report
        .signatures
        .iter()
        .find(|s| s.claimed_name.as_deref() == Some("Alice"))
        .expect("Alice signature present");
    let bob = report
        .signatures
        .iter()
        .find(|s| s.claimed_name.as_deref() == Some("Bob"))
        .expect("Bob signature present");
    assert!(alice.integrity_valid);
    assert!(!alice.covers_whole_document); // Bob signed incrementally after Alice
    assert!(bob.integrity_valid);
    assert!(bob.covers_whole_document);
}

#[test]
fn signs_with_rsa_leaf_and_validates_two_tier_ca_chain() {
    // Build a real Root CA (P-256) -> Leaf Signer (RSA-2048) certificate chain.
    let mut root_secret = [0_u8; 32];
    root_secret[31] = 7;
    let root_key = P256SigningKey::from_bytes(&root_secret.into()).unwrap();
    let root_cert_der = build_test_cert(
        "Test Root CA",
        "Test Root CA",
        &p256_spki(&root_key),
        true,
        &TestIssuer::P256(&root_key),
        1,
    );
    let root_cert = Certificate::from_der(&root_cert_der).unwrap();
    let root_pem = root_cert.to_pem(LineEnding::LF).unwrap();

    // Generate RSA-2048 leaf key and sign its certificate with Root CA.
    let mut rng = DummyRng(0x55AA_1234_9876_CAFE);
    let leaf_rsa = RsaPrivateKey::new(&mut rng, 2048).expect("RSA-2048 keygen");
    let leaf_spki = rsa_spki(&leaf_rsa);
    let leaf_cert_der = build_test_cert(
        "Test Root CA",
        "Enterprise RSA Signer",
        &leaf_spki,
        false,
        &TestIssuer::P256(&root_key),
        2,
    );
    let leaf_cert = Certificate::from_der(&leaf_cert_der).unwrap();
    let leaf_cert_pem = leaf_cert.to_pem(LineEnding::LF).unwrap();
    let leaf_key_pem = leaf_rsa.to_pkcs8_pem(LineEnding::LF).unwrap();

    let original = sample_pdf("Enterprise Invoice #42");
    let signed = sign_pdf(
        &original,
        &SignOptions {
            signer_name: "Enterprise RSA Signer".to_owned(),
            private_key_pem: Some(leaf_key_pem.to_string()),
            certificate_pem: Some(leaf_cert_pem),
            signing_time_unix: Some(1_767_000_000),
            ..SignOptions::default()
        },
    )
    .expect("RSA signing with CA-issued cert should succeed");

    assert_eq!(signed.algorithm, "RSA-PKCS1v15-SHA256");
    assert!(signed.generated_certificate_pem.is_none());

    // Without trusted root: cryptographic integrity is valid, but chain is untrusted.
    let untrusted = verify_signatures(&signed.signed_pdf, None).expect("verify untrusted");
    assert!(untrusted.signatures[0].integrity_valid);
    assert!(!untrusted.signatures[0].trusted_by_root);

    // With trusted Root CA PEM: full chain validated and trusted!
    let trusted =
        verify_signatures(&signed.signed_pdf, Some(&root_pem)).expect("verify with root CA");
    let sig = &trusted.signatures[0];
    assert!(sig.integrity_valid);
    assert!(sig.chain_valid);
    assert!(sig.trusted_by_root);
    assert_eq!(sig.chain_subjects.len(), 2);

    // Mismatched key + cert must be rejected cleanly.
    let mismatch = sign_pdf(
        &original,
        &SignOptions {
            private_key_pem: Some(leaf_key_pem.to_string()),
            certificate_pem: Some(root_pem),
            ..SignOptions::default()
        },
    );
    assert!(matches!(mismatch, Err(Error::InvalidSignature { .. })));
}

// --- Minimal test helpers to mint a Root CA + RSA leaf X.509 v3 cert ---

struct DummyRng(u64);
impl rsa::rand_core::TryRng for DummyRng {
    type Error = core::convert::Infallible;
    #[allow(clippy::cast_possible_truncation)]
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Ok(self.try_next_u64()? as u32)
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        // xorshift64* (test-only deterministic keygen)
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        Ok(x.wrapping_mul(0x2545_F491_4F6C_DD1D))
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
        for chunk in dest.chunks_mut(8) {
            let v = self.try_next_u64()?.to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
        Ok(())
    }
}
impl rsa::rand_core::TryCryptoRng for DummyRng {}

enum TestIssuer<'a> {
    P256(&'a P256SigningKey),
    #[allow(dead_code)]
    Rsa(&'a RsaPrivateKey),
}

fn der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    if body.len() < 128 {
        out.push(u8::try_from(body.len()).unwrap());
    } else {
        let b = body.len().to_be_bytes();
        let pos = b.iter().position(|&x| x != 0).unwrap();
        let s = &b[pos..];
        out.push(0x80 | u8::try_from(s.len()).unwrap());
        out.extend_from_slice(s);
    }
    out.extend_from_slice(body);
    out
}
fn der_seq(items: &[Vec<u8>]) -> Vec<u8> {
    der_tlv(0x30, &items.concat())
}
fn der_int(raw: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    if raw.first().is_some_and(|&x| x & 0x80 != 0) {
        b.push(0);
    }
    b.extend_from_slice(raw);
    der_tlv(0x02, &b)
}
fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
    let mut b = vec![0];
    b.extend_from_slice(bytes);
    der_tlv(0x03, &b)
}
fn p256_spki(key: &P256SigningKey) -> Vec<u8> {
    let pt = key.verifying_key().to_sec1_point(false);
    der_seq(&[
        der_seq(&[
            der_tlv(0x06, &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01]),
            der_tlv(0x06, &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07]),
        ]),
        der_bit_string(pt.as_bytes()),
    ])
}
fn rsa_spki(key: &RsaPrivateKey) -> Vec<u8> {
    key.to_public_key()
        .to_public_key_der()
        .expect("RSA SPKI DER")
        .as_bytes()
        .to_vec()
}
fn x509_cn(cn: &str) -> Vec<u8> {
    der_seq(&[der_tlv(
        0x31,
        &der_seq(&[
            der_tlv(0x06, &[0x55, 0x04, 0x03]),
            der_tlv(0x0C, cn.as_bytes()),
        ]),
    )])
}
fn build_test_cert(
    issuer_cn: &str,
    subject_cn: &str,
    spki: &[u8],
    is_ca: bool,
    issuer: &TestIssuer<'_>,
    serial: u8,
) -> Vec<u8> {
    let sig_alg = match issuer {
        TestIssuer::P256(_) => der_seq(&[der_tlv(
            0x06,
            &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02],
        )]),
        TestIssuer::Rsa(_) => der_seq(&[
            der_tlv(
                0x06,
                &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B],
            ),
            vec![0x05, 0x00],
        ]),
    };
    let bc_val = if is_ca {
        der_seq(&[vec![0x01, 0x01, 0xFF]])
    } else {
        der_seq(&[])
    };
    let ext_bc = der_seq(&[
        der_tlv(0x06, &[0x55, 0x1D, 0x13]),
        vec![0x01, 0x01, 0xFF],
        der_tlv(0x04, &bc_val),
    ]);
    let tbs = der_seq(&[
        der_tlv(0xA0, &der_int(&[2])),
        der_int(&[serial]),
        sig_alg.clone(),
        x509_cn(issuer_cn),
        der_seq(&[
            der_tlv(0x17, b"250101000000Z"),
            der_tlv(0x17, b"300101000000Z"),
        ]),
        x509_cn(subject_cn),
        spki.to_vec(),
        der_tlv(0xA3, &der_seq(&[ext_bc])),
    ]);
    let sig_bytes = match issuer {
        TestIssuer::P256(k) => {
            let s: P256DerSignature = k.sign(&tbs);
            s.as_bytes().to_vec()
        }
        TestIssuer::Rsa(k) => {
            let s: RsaSignature = RsaSigningKey::<Sha256>::new((*k).clone()).sign(&tbs);
            s.to_vec()
        }
    };
    der_seq(&[tbs, sig_alg, der_bit_string(&sig_bytes)])
}
