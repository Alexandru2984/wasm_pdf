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
`rotation_degrees`, and `opacity`. Text is appended to the page content stream;
the current standard-font implementation accepts printable ASCII.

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
