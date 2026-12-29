use std::collections::BTreeMap;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::encryption::{DecryptionError, EncryptionState, EncryptionVersion, Permissions};
use lopdf::{Document, LoadOptions, Object, StringFormat};
use serde::{Deserialize, Serialize};

use crate::{Error, Result, load_document, save_document, validate_input_size};

const MAX_PASSWORD_BYTES: usize = 127;

/// Granular PDF permissions embedded in an encrypted document.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct PdfPermissions {
    pub allow_print: bool,
    pub allow_high_quality_print: bool,
    pub allow_copy: bool,
    pub allow_modify: bool,
    pub allow_annotate: bool,
    pub allow_fill_forms: bool,
    pub allow_assemble: bool,
}

impl Default for PdfPermissions {
    fn default() -> Self {
        Self {
            allow_print: true,
            allow_high_quality_print: true,
            allow_copy: false,
            allow_modify: false,
            allow_annotate: false,
            allow_fill_forms: true,
            allow_assemble: false,
        }
    }
}

impl PdfPermissions {
    fn into_lopdf(self) -> Permissions {
        let mut flags = Permissions::COPYABLE_FOR_ACCESSIBILITY;
        if self.allow_print {
            flags |= Permissions::PRINTABLE;
        }
        if self.allow_high_quality_print {
            flags |= Permissions::PRINTABLE_IN_HIGH_QUALITY;
        }
        if self.allow_copy {
            flags |= Permissions::COPYABLE;
        }
        if self.allow_modify {
            flags |= Permissions::MODIFIABLE;
        }
        if self.allow_annotate {
            flags |= Permissions::ANNOTABLE;
        }
        if self.allow_fill_forms {
            flags |= Permissions::FILLABLE;
        }
        if self.allow_assemble {
            flags |= Permissions::ASSEMBLABLE;
        }
        flags
    }
}

/// Password and permission configuration for AES-256 (ISO 32000-2 V5/R6) PDF encryption.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct EncryptOptions {
    /// Password required to open the PDF (may be empty if only owner restrictions are set).
    #[serde(default)]
    pub user_password: String,
    /// Password granting full owner privileges. Defaults to `user_password` when empty.
    #[serde(default)]
    pub owner_password: String,
    #[serde(default)]
    pub permissions: PdfPermissions,
}

/// Encrypt a PDF document with ISO 32000-2 AES-256 (V=5, R=6).
///
/// # Errors
///
/// Returns an error if the document is oversized, malformed, already encrypted,
/// or if both passwords are empty or exceed 127 UTF-8 bytes.
pub fn encrypt_pdf(document: &[u8], options: &EncryptOptions) -> Result<Vec<u8>> {
    validate_input_size([document])?;
    if options.user_password.is_empty() && options.owner_password.is_empty() {
        return Err(Error::InvalidEncryption {
            reason: "provide at least a user password or an owner password".to_owned(),
        });
    }
    if options.user_password.len() > MAX_PASSWORD_BYTES
        || options.owner_password.len() > MAX_PASSWORD_BYTES
    {
        return Err(Error::InvalidEncryption {
            reason: format!("passwords must be at most {MAX_PASSWORD_BYTES} UTF-8 bytes"),
        });
    }

    let mut source = load_document(document, 0)?;
    ensure_trailer_id(&mut source)?;
    if source.version.as_str() < "2.0" {
        "2.0".clone_into(&mut source.version);
    }

    let mut file_encryption_key = [0_u8; 32];
    getrandom::fill(&mut file_encryption_key).map_err(|error| Error::InvalidEncryption {
        reason: format!("failed to generate cryptographic key: {error}"),
    })?;

    let effective_owner = if options.owner_password.is_empty() {
        options.user_password.as_str()
    } else {
        options.owner_password.as_str()
    };

    let mut crypt_filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
    crypt_filters.insert(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter));

    let state = EncryptionState::try_from(EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters,
        file_encryption_key: &file_encryption_key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: effective_owner,
        user_password: options.user_password.as_str(),
        permissions: options.permissions.into_lopdf(),
    })
    .map_err(|error| Error::InvalidEncryption {
        reason: error.to_string(),
    })?;

    source
        .encrypt(&state)
        .map_err(|error| Error::InvalidEncryption {
            reason: error.to_string(),
        })?;
    save_document(&mut source)
}

/// Remove password protection from an encrypted PDF (RC4-40/128, AES-128, or AES-256).
///
/// # Errors
///
/// Returns [`Error::NotEncrypted`] when the input PDF is not encrypted,
/// [`Error::IncorrectPassword`] when authentication fails, or an input/write error.
pub fn decrypt_pdf(document: &[u8], password: &str) -> Result<Vec<u8>> {
    validate_input_size([document])?;
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(Error::IncorrectPassword);
    }

    let mut loaded =
        match Document::load_mem_with_options(document, LoadOptions::with_password(password)) {
            Ok(doc) => doc,
            Err(
                lopdf::Error::InvalidPassword
                | lopdf::Error::Decryption(
                    DecryptionError::IncorrectPassword | DecryptionError::Padding,
                ),
            ) => {
                return Err(Error::IncorrectPassword);
            }
            Err(lopdf::Error::NotEncrypted) => {
                return Err(Error::NotEncrypted);
            }
            Err(error) => {
                return Err(Error::InvalidPdf {
                    input_index: 0,
                    reason: error.to_string(),
                });
            }
        };

    if !loaded.was_encrypted() && !loaded.is_encrypted() {
        return Err(Error::NotEncrypted);
    }
    if loaded.is_encrypted() {
        return Err(Error::IncorrectPassword);
    }
    if loaded.get_pages().is_empty() {
        return Err(Error::EmptyPdf { input_index: 0 });
    }
    loaded.encryption_state = None;
    loaded.prune_objects();
    save_document(&mut loaded)
}

fn ensure_trailer_id(document: &mut Document) -> Result<()> {
    let valid_existing = document
        .trailer
        .get(b"ID")
        .ok()
        .and_then(|obj| obj.as_array().ok())
        .is_some_and(|items| items.len() >= 2);
    if valid_existing {
        return Ok(());
    }

    let mut id_bytes = [0_u8; 16];
    getrandom::fill(&mut id_bytes).map_err(|error| Error::InvalidEncryption {
        reason: format!("failed to generate trailer ID: {error}"),
    })?;
    let id_obj = Object::String(id_bytes.to_vec(), StringFormat::Hexadecimal);
    document
        .trailer
        .set(b"ID", Object::Array(vec![id_obj.clone(), id_obj]));
    Ok(())
}
