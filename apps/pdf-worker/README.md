# PDF worker

Build the Rust module with `wasm-pack build apps/pdf-worker --target web`. The
container and CI builds place the generated bindings at
`/assets/pdf-worker/`; `js/worker.js` is loaded as an ES module worker.

Requests use protocol version `1`:

```js
worker.postMessage(
  {
    protocol_version: 1,
    request_id: crypto.randomUUID(),
    operation: "merge",
    documents: pdfFiles.map((file) => new Uint8Array(file)),
  },
  pdfFiles,
);
```

Split requests use `operation: "split"`, one `document` byte array and an array
of inclusive, one-based `{ start, end }` ranges. Successful responses contain
transferable `Uint8Array` values under `files[].bytes`.

Rotate requests use `operation: "rotate"`, one `document`, optional inclusive
`ranges` (empty means all pages), and `angle_degrees` set to `90`, `180`, or
`270`. The output is one transformed PDF.

Reorder requests use `operation: "reorder"`, one `document`, and an `order`
array containing a complete one-based page permutation. Missing, duplicate, or
out-of-bounds page numbers are rejected instead of dropping content silently.

Crop requests use `operation: "crop"`, one `document`, optional inclusive
`ranges`, and `rectangle: { left, bottom, right, top }` in PDF points. Empty
ranges select all pages; the rectangle must fit every selected page's MediaBox.

Watermark requests use `operation: "watermark"`, one `document`, optional
`ranges`, and `options` containing `text`, `x`, `y`, `font_size`,
`rotation_degrees`, and `opacity`. Pure printable ASCII uses Helvetica Type1;
non-ASCII Unicode text (including Romanian diacritics) dynamically subsets and
embeds a TrueType `Type0`/`CIDFontType2` font with a `ToUnicode` CMap.

Extract Text requests use `operation: "extract_text"`, one `document`, and
optional `ranges`. The result is `extract-text.txt` with
`text/plain;charset=utf-8`; extraction is bounded per decompressed page.

Flatten requests use `operation: "flatten"` and one `document`. AcroForm widget
appearances (including non-identity `/Matrix` transforms) become page content
while non-widget annotations remain intact.

Compress requests use `operation: "compress"`, one `document`, and optional
`options: { strip_metadata: boolean }`. Uncompressed streams are Flate-encoded
only when it reduces size, unreferenced objects are pruned, and `/Info` plus
catalog `/Metadata` are removed when requested.

Delete Pages requests use `operation: "delete_pages"`, one `document`, and
non-empty inclusive `ranges`. At least one page must remain in the document.

Inspect requests use `operation: "inspect"` and one `document`. The worker
returns `status: "inspected"` with `info` containing PDF version, page count,
effective page dimensions, AcroForm widget count, and trailer metadata.

Images to PDF requests use `operation: "images_to_pdf"`, `images` (1 to 128
JPEG or 8-bit PNG byte buffers), and optional `options: { page_size, margin_pt }`.
JPEG bytes embed via `/DCTDecode` without re-encoding; PNG transparency embeds
as a PDF `/SMask`.

Page Numbers requests use `operation: "page_numbers"`, one `document`, optional
`ranges`, and `options: { template, position, start_number, font_size, margin_pt, opacity }`.
Supports `{page}` and `{total}` placeholders and automatic Unicode subsetting.

Update Metadata requests use `operation: "update_metadata"`, one `document`,
and `update: { title, author, subject, keywords, creator, producer, clear_xmp }`.
Non-ASCII fields are encoded in UTF-16BE with BOM per ISO 32000-1.

Extract Images requests use `operation: "extract_images"`, one `document`, and
optional inclusive `ranges`. Embedded `/DCTDecode` streams export verbatim as
`image/jpeg`; 8-bit `DeviceRGB`/`DeviceGray` streams (including `/SMask` alpha)
export as `image/png`.

Redact requests use `operation: "redact"`, one `document`, and non-empty
`regions: [{ page, left, bottom, right, top }]` in PDF points. Overlapping text
operators (with per-segment `TJ` removal), Image XObjects, nested Form XObjects,
and annotations are stripped from the PDF before painting opaque black bars and
pruning orphaned objects.

Render Pages requests use `operation: "render_pages"`, one `document`, optional
`ranges`, and `options: { dpi, max_dimension_px, transparent_background }`.
Rasterizes pages in pure Rust via `hayro` (bounded to 64 pages / 64 MP per
call) and returns PNG `WorkerFile`s with `page_number`, `width`, and `height`.

Encrypt requests use `operation: "encrypt"`, one `document`, and
`options: { user_password, owner_password, permissions }` to apply ISO 32000-2
AES-256 (V=5, R=6) encryption using a CSPRNG file encryption key.

Decrypt requests use `operation: "decrypt"`, one `document`, and `password` to
remove RC4, AES-128, or AES-256 encryption and return an unlocked PDF.

Sign requests use `operation: "sign"`, one `document`, and `options`
(`signer_name`, optional `organization`, `reason`, `location`, `contact_info`,
optional PEM `private_key_pem` + `certificate_pem`, optional `visible_stamp`).
Appends an ISO 32000-1 incremental update with `/ByteRange` and RFC 5652
detached CMS `SignedData` (`adbe.pkcs7.detached`, ECDSA P-256 or RSA-SHA256).

Verify Signatures requests use `operation: "verify_signatures"`, one `document`,
and optional `trusted_roots_pem`. Returns `status: "verified"` with a
`SignatureVerificationReport` covering `/ByteRange` integrity, whole-document
coverage, cryptographic verification, and X.509 certificate chain validation.

Bundle ZIP requests use `operation: "bundle_zip"`, optional `archive_name`, and
`files: [{ name, bytes }]`. Packages up to 512 files into a standard PKZIP
archive (`application/zip`) using STORE for pre-compressed media and DEFLATE
when beneficial.

Annotate requests use `operation: "annotate"`, one `document`, and a non-empty
`annotations` array (up to 512 items) with `kind: "text" | "highlight" | "rectangle" | "freehand"`.
Text annotations automatically embed a subsetted Unicode TrueType font when
needed; highlights apply an `/ExtGState` with `/BM /Multiply` so underlying text
remains readable.

Inspect Forms requests use `operation: "inspect_forms"` and one `document`.
Returns `status: "forms_inspected"` with a `fields` list describing each
AcroForm field (`name`, `field_type`, `value`, `tooltip`, `options`,
`page_number`, `read_only`, `multiline`).

Fill Form requests use `operation: "fill_form"`, one `document`, and
`options: { values, flatten }`. Updates text, checkbox, and choice fields,
regenerates crisp Unicode `/AP /N` widget appearance streams (clearing
`NeedAppearances`), and optionally flattens widgets into page content.

PDF/A-2b conversion requests use `operation: "pdf_a"`, one `document`, and
optional `options: { title, author }`. Returns `status: "pdf_a_converted"` with
`files` containing the converted PDF and a `report` (`PdfAValidationReport`)
covering 10 ISO 19005-2 compliance checks (sRGB ICC `GTS_PDFA1`, uncompressed
synced XMP, Base-14 TrueType substitution, no encryption, no JS/active actions,
no LZW, explicit reporting of unembedded non-Base-14 fonts).

Validate PDF/A-2b requests use `operation: "validate_pdf_a"` and one `document`,
returning `status: "pdf_a_validated"` with a `PdfAValidationReport` without
modifying the file.


Visual comparison requests use `operation: "compare"`, exactly two buffers in
`documents` (original, revised) and optional `options: { dpi, threshold }`.
The `compared` response contains a `report` with aggregate and per-page pixel
metrics plus PNG `files`. Limits are 32 pages, 1600 pixels per edge and 64 million
comparison pixels per request.

N-Up requests use `operation: "nup"`, one `document` and optional
`options: { columns, rows, width, height, margin, gap }` (dimensions in PDF
points). Each sheet contains vector page content in row-major order. Interactive
annotations and original navigation are omitted. Use flatten beforehand for
form appearances.

Bookmark replacement requests use `operation: "set_bookmarks"`, one `document`
and `entries: [{ title, page, depth }]` (1-based page, depth defaults to 0).
Entries are in preorder with nesting limited to depth 8. An empty list removes
the outline. Both N-Up and bookmarks return normal `success` PDF files.


OCR requests use `operation: "ocr"`, one `document`, page `ranges`
(an empty list selects all pages), and
`options: { language: "ron", dpi: 200, searchable_pdf: true }`.
Languages are `ron`, `eng` or `ron_eng`. DPI is 144–240, with a 2400 pixel
longest-edge cap, maximum 12 pages and 64 million total raster pixels.

The persistent PDF worker renders pages in Rust WASM, transfers PNG buffers
locally to a short-lived OCR worker using Tesseract.js WASM, then builds
the UTF-8 text file and optionally an invisible text layer in Rust. Model
files and the WASM core are vendored into the frontend image at build time
using pinned checksums. No document or raster data is uploaded.
The `ocr_completed` response includes `files` and a report of page confidence,
recognized line count, layer status and any characters replaced in the
embedded font. Romanian modes normalize the historical cedilla forms to modern comma-below
characters. Existing extractable text is preserved, alongside the original
page streams. `ocr_render` and the final Rust OCR request containing
`recognized` pages are internal stages of this operation.
