use std::io::Read;

use flate2::read::DeflateDecoder;
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use pdf_engine::{
    EncryptOptions, Error, PdfPermissions, ZipFileEntry, create_zip, decrypt_pdf, encrypt_pdf,
    extract_text, inspect,
};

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
            Operation::new("Tf", vec!["F1".into(), 14.into()]),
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
fn encrypts_aes256_and_decrypts_with_user_or_owner_password() {
    let plain = sample_pdf("Confidential contract 2026");

    let encrypted = encrypt_pdf(
        &plain,
        &EncryptOptions {
            user_password: "user-secret-123".to_owned(),
            owner_password: "owner-master-456".to_owned(),
            permissions: PdfPermissions {
                allow_print: true,
                allow_copy: false,
                ..PdfPermissions::default()
            },
        },
    )
    .expect("AES-256 encryption should succeed");

    // Raw text must not appear in plaintext in the encrypted PDF bytes.
    assert!(
        !encrypted
            .windows(b"Confidential contract 2026".len())
            .any(|w| w == b"Confidential contract 2026"),
        "plaintext content leaked into encrypted PDF"
    );

    // Inspect reports encrypted: true gracefully instead of crashing.
    let info = inspect(&encrypted).expect("inspect should report encrypted flag");
    assert!(info.encrypted);

    // Other operations reject encrypted documents until decrypted.
    assert!(matches!(
        extract_text(&encrypted, &[]),
        Err(Error::EncryptedPdf { input_index: 0 })
    ));

    // Wrong password fails with stable error.
    assert_eq!(
        decrypt_pdf(&encrypted, "wrong-password"),
        Err(Error::IncorrectPassword)
    );

    // Decrypt with user password restores exact text.
    let unlocked_user =
        decrypt_pdf(&encrypted, "user-secret-123").expect("user password should decrypt");
    assert!(!inspect(&unlocked_user).expect("inspect unlocked").encrypted);
    assert!(
        extract_text(&unlocked_user, &[])
            .expect("extract text after unlock")
            .contains("Confidential contract 2026")
    );

    // Decrypt with owner password also works.
    let unlocked_owner =
        decrypt_pdf(&encrypted, "owner-master-456").expect("owner password should decrypt");
    assert!(
        extract_text(&unlocked_owner, &[])
            .expect("extract text after owner unlock")
            .contains("Confidential contract 2026")
    );
}

#[test]
fn rejects_empty_passwords_and_unencrypted_decryption() {
    let plain = sample_pdf("Hello world");

    assert!(matches!(
        encrypt_pdf(&plain, &EncryptOptions::default()),
        Err(Error::InvalidEncryption { .. })
    ));

    assert_eq!(decrypt_pdf(&plain, "anything"), Err(Error::NotEncrypted));

    // Owner-only password (empty user password) still encrypts and decrypts.
    let owner_only = encrypt_pdf(
        &plain,
        &EncryptOptions {
            user_password: String::new(),
            owner_password: "owner-only-pass".to_owned(),
            permissions: PdfPermissions::default(),
        },
    )
    .expect("owner-only encryption should work");
    assert!(inspect(&owner_only).unwrap().encrypted);
    let decrypted = decrypt_pdf(&owner_only, "owner-only-pass").expect("decrypt owner-only");
    assert!(
        extract_text(&decrypted, &[])
            .unwrap()
            .contains("Hello world")
    );
}

#[test]
fn creates_valid_zip_archive_with_sanitized_names_and_roundtrip_entries() {
    let repeatable_text = "Bună ziua România! ".repeat(40).into_bytes();
    let fake_jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46];

    let entries = vec![
        ZipFileEntry {
            name: "../../etc/passwd/report.txt".to_owned(),
            bytes: repeatable_text.clone(),
        },
        ZipFileEntry {
            name: "report.txt".to_owned(),
            bytes: b"duplicate name entry".to_vec(),
        },
        ZipFileEntry {
            name: "photo.jpg".to_owned(),
            bytes: fake_jpg.clone(),
        },
    ];

    let zip = create_zip(&entries).expect("create_zip should succeed");
    assert_eq!(&zip[0..4], b"PK\x03\x04");

    // Parse every local file header and verify names + decompressed contents.
    let mut cursor = 0_usize;
    let mut parsed = Vec::new();
    while cursor + 4 <= zip.len() && &zip[cursor..cursor + 4] == b"PK\x03\x04" {
        let method = u16::from_le_bytes([zip[cursor + 8], zip[cursor + 9]]);
        let comp_size =
            u32::from_le_bytes(zip[cursor + 18..cursor + 22].try_into().unwrap()) as usize;
        let uncomp_size =
            u32::from_le_bytes(zip[cursor + 22..cursor + 26].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes([zip[cursor + 26], zip[cursor + 27]]) as usize;
        let extra_len = u16::from_le_bytes([zip[cursor + 28], zip[cursor + 29]]) as usize;
        let name_start = cursor + 30;
        let name = String::from_utf8(zip[name_start..name_start + name_len].to_vec()).unwrap();
        let data_start = name_start + name_len + extra_len;
        let data = &zip[data_start..data_start + comp_size];

        let decoded = match method {
            0 => data.to_vec(),
            8 => {
                let mut decoder = DeflateDecoder::new(data);
                let mut buf = Vec::new();
                decoder
                    .read_to_end(&mut buf)
                    .expect("deflate should decode");
                buf
            }
            other => panic!("unexpected ZIP compression method {other}"),
        };
        assert_eq!(decoded.len(), uncomp_size);
        parsed.push((name, method, decoded));
        cursor = data_start + comp_size;
    }

    // Central directory starts right after local entries.
    assert_eq!(&zip[cursor..cursor + 4], b"PK\x01\x02");
    assert_eq!(parsed.len(), 3);
    // Path traversal stripped, duplicate deduplicated, JPEG stored uncompressed.
    assert_eq!(parsed[0].0, "report.txt");
    assert_eq!(parsed[0].1, 8); // Deflated!
    assert_eq!(parsed[0].2, repeatable_text);
    assert_eq!(parsed[1].0, "report-2.txt");
    assert_eq!(parsed[1].2, b"duplicate name entry");
    assert_eq!(parsed[2].0, "photo.jpg");
    assert_eq!(parsed[2].1, 0); // Stored!
    assert_eq!(parsed[2].2, fake_jpg);

    assert!(matches!(create_zip(&[]), Err(Error::InvalidZip { .. })));
}
