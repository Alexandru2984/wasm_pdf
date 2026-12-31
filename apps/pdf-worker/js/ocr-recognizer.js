import Tesseract from "/assets/ocr/tesseract.esm.min.js";

const assets = new URL("/assets/ocr/", self.location.origin).href;

function languageCode(language) {
  switch (language) {
    case "eng": return "eng";
    case "ron": return "ron";
    case "ron_eng": return "ron+eng";
    default: throw new Error("Unsupported OCR language.");
  }
}

function extractLines(blocks, width, height) {
  const result = [];
  for (const block of blocks ?? []) {
    for (const paragraph of block.paragraphs ?? []) {
      for (const line of paragraph.lines ?? []) {
        const text = line.text.trim().replace(/\s+/gu, " ");
        if (!text) continue;
        const x0 = Math.max(0, Math.min(width, Math.floor(line.bbox.x0)));
        const y0 = Math.max(0, Math.min(height, Math.floor(line.bbox.y0)));
        const x1 = Math.max(0, Math.min(width, Math.ceil(line.bbox.x1)));
        const y1 = Math.max(0, Math.min(height, Math.ceil(line.bbox.y1)));
        if (x1 > x0 && y1 > y0) result.push({ text, x0, y0, x1, y1 });
      }
    }
  }
  return result;
}

self.onmessage = async ({ data }) => {
  let worker;
  try {
    // All library and language paths are explicit and same-origin; no runtime
    // dependency downloads or OCR requests to third parties.
    worker = await Tesseract.createWorker(languageCode(data.language), Tesseract.OEM.LSTM_ONLY, {
      workerPath: assets + "worker.min.js",
      corePath: assets,
      langPath: assets,
      workerBlobURL: false,
      gzip: false,
      cacheMethod: "none",
      errorHandler: () => self.postMessage({ ok: false, message: "Local OCR model loading or recognition failed." }),
    });
    await worker.setParameters({ user_defined_dpi: String(data.dpi) });
    const pages = [];
    for (const file of data.files) {
      const { data: result } = await worker.recognize(file.bytes, {}, { text: true, blocks: true });
      pages.push({
        page_number: file.page_number,
        width: file.width,
        height: file.height,
        confidence: Math.max(0, Math.min(100, result.confidence || 0)),
        text: result.text || "",
        lines: extractLines(result.blocks, file.width, file.height),
      });
      // Drop the input bitmap as soon as its page has been recognized.
      file.bytes = null;
    }
    await worker.terminate();
    worker = null;
    self.postMessage({ ok: true, pages });
  } catch {
    self.postMessage({ ok: false, message: "Could not recognize text with the local OCR engine." });
  } finally {
    if (worker) await worker.terminate();
  }
};
