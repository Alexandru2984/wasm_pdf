// The PDF worker owns the source bytes. Only rasterized pages are transferred
// to this per-request recognizer worker, which is always terminated.
async function recognizePages(files, options) {
  const recognizer = new Worker(new URL("./ocr-recognizer.js", import.meta.url), {
    type: "module",
  });
  let timer;
  try {
    return await new Promise((resolve, reject) => {
      timer = setTimeout(
        () => reject(new Error("OCR exceeded the processing time limit. Select fewer pages.")),
        Math.max(120_000, files.length * 30_000),
      );
      recognizer.onmessage = ({ data }) => {
        if (data.ok === true) resolve(data.pages);
        else reject(new Error(data.message || "OCR recognition failed."));
      };
      recognizer.onerror = () => reject(new Error("Could not start the local OCR engine."));
      recognizer.onmessageerror = () => reject(new Error("Invalid OCR worker response."));
      recognizer.postMessage(
        { files, language: options.language, dpi: options.dpi },
        files.map(({ bytes }) => bytes.buffer),
      );
    });
  } finally {
    clearTimeout(timer);
    recognizer.terminate();
  }
}

export async function processOcr(request, handleRequest) {
  const start = performance.now();
  const rendered = handleRequest({ ...request, operation: "ocr_render" });
  if (rendered.status !== "success") return rendered;

  try {
    const recognized = await recognizePages(rendered.files, request.options);
    const response = handleRequest({ ...request, recognized });
    response.duration_ms = Math.round(performance.now() - start);
    return response;
  } catch (error) {
    return {
      protocol_version: 1,
      request_id: request.request_id,
      operation: "ocr",
      status: "error",
      code: "ocr_failed",
      message: error instanceof Error ? error.message : "Local OCR failed.",
      duration_ms: Math.round(performance.now() - start),
    };
  }
}
