use lopdf::Object;
use serde::{Deserialize, Serialize};

use crate::{Result, load_document, save_document, validate_input_size};

/// Approximate dictionary overhead introduced by adding `/Filter /FlateDecode`.
const FLATE_FILTER_OVERHEAD_BYTES: usize = 24;

/// Options controlling lossless PDF stream compression and metadata cleanup.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct CompressOptions {
    /// Remove the trailer `/Info` dictionary and catalog `/Metadata` XMP stream.
    #[serde(default)]
    pub strip_metadata: bool,
}

/// Optimize a PDF locally by compressing streams only when it reduces byte
/// size, removing zero-length streams and unreferenced objects, and optionally
/// scrubbing document metadata.
///
/// # Errors
///
/// Returns an error for oversized input, a malformed or encrypted document, or
/// a serialization failure.
pub fn compress(document: &[u8], options: &CompressOptions) -> Result<Vec<u8>> {
    validate_input_size([document])?;
    let mut output = load_document(document, 0)?;

    if options.strip_metadata {
        output.trailer.remove(b"Info");
        if let Ok(catalog) = output.catalog_mut() {
            catalog.remove(b"Metadata");
        }
    }

    for object in output.objects.values_mut() {
        let Object::Stream(stream) = object else {
            continue;
        };
        if stream.is_compressed() || stream.content.len() <= FLATE_FILTER_OVERHEAD_BYTES {
            continue;
        }
        let original_len = stream.content.len();
        let mut candidate = stream.clone();
        if candidate.compress().is_ok()
            && candidate
                .content
                .len()
                .saturating_add(FLATE_FILTER_OVERHEAD_BYTES)
                < original_len
        {
            *stream = candidate;
        }
    }

    output.delete_zero_length_streams();
    output.prune_objects();
    output.renumber_objects();

    save_document(&mut output)
}
