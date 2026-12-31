import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";

// Small deterministic fixture with a font and text stream on each page.
export function makePdf(labels) {
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  ];
  const pages = [];
  for (const label of labels) {
    const content = `BT /F1 24 Tf 72 720 Td (${label}) Tj ET`;
    const contentId = objects.push(`<< /Length ${content.length} >>\nstream\n${content}\nendstream`);
    const pageId = objects.push(
      `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents ${contentId} 0 R >>`,
    );
    pages.push(`${pageId} 0 R`);
  }
  objects[1] = `<< /Type /Pages /Kids [${pages.join(" ")}] /Count ${pages.length} >>`;

  let pdf = "%PDF-1.4\n";
  const offsets = [];
  for (const [index, object] of objects.entries()) {
    offsets.push(pdf.length);
    pdf += `${index + 1} 0 obj\n${object}\nendobj\n`;
  }
  const start = pdf.length;
  pdf += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const offset of offsets) {
    pdf += `${String(offset).padStart(10, "0")} 00000 n \n`;
  }
  pdf += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${start}\n%%EOF\n`;
  return pdf;
}

async function expectTelemetry(browser, operation, requestStart) {
  await browser.waitFor(() => browser.requests.slice(requestStart).some((request) => {
    if (request.url !== browser.origin + "/api/v1/telemetry/pdf-operations" ||
        request.method !== "POST" || request.status !== 202 || !request.postData) {
      return false;
    }
    const payload = JSON.parse(request.postData);
    return payload.operation === operation && payload.status === "success";
  }), `PDF telemetry for ${operation}`);
}

async function testOcr(browser) {
  // Generate an image-only multilingual scan using the real browser canvas,
  // then wrap it into PDF using the normal image converter.
  const scanPath = path.join(browser.workDir, "scan.png");
  const encoded = await browser.evaluate(`(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 1200;
    canvas.height = 760;
    const context = canvas.getContext("2d");
    context.fillStyle = "#fff";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.fillStyle = "#000";
    context.font = "52px DejaVu Sans, sans-serif";
    context.fillText("România este o țară.", 80, 190);
    context.fillText("Știință și educație.", 80, 300);
    context.fillText("English scanned invoice.", 80, 410);
    return canvas.toDataURL("image/png").split(",")[1];
  })()`);
  await writeFile(scanPath, Buffer.from(encoded, "base64"));

  await browser.navigate("/images-to-pdf", "#image-page-size");
  await browser.selectFiles([scanPath]);
  const imageRequestStart = browser.requests.length;
  await browser.click(".process-button:not(.account-submit)");
  const scan = await browser.download("images-to-pdf-1.pdf");
  assert.equal(execFileSync("pdftotext", [scan, "-"], { encoding: "utf8" }).trim(), "");
  await expectTelemetry(browser, "images_to_pdf", imageRequestStart);

  await browser.navigate("/ocr", "#ocr-language");
  await browser.selectFiles([scan]);
  await browser.evaluate(`(() => {
    const field = document.querySelector("#ocr-language");
    field.value = "ron";
    field.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  const romanianRequestStart = browser.requests.length;
  await browser.click(".process-button:not(.account-submit)");
  await browser.waitForExpression(
    "document.body.innerText.includes('Rezultat OCR') || !!document.querySelector('.notice.error')",
    "local OCR result",
    180_000,
  );
  const error = await browser.evaluate("document.querySelector('.notice.error')?.textContent || ''");
  assert.equal(error, "", "OCR browser error");
  await browser.waitForExpression("document.body.innerText.includes('Strat de text adăugat')", "invisible OCR layer");
  const text = await readFile(await browser.download("ocr-text.txt"), "utf8");
  assert(text.includes("România"), "Romanian OCR text");
  assert(text.includes("țară"), `Romanian OCR diacritics: ${JSON.stringify(text)}`);
  assert(text.includes("English scanned invoice"), "English OCR text");
  const output = await browser.download("ocr-1.pdf");
  execFileSync("qpdf", ["--check", output], { stdio: "pipe" });
  const extracted = execFileSync("pdftotext", [output, "-"], { encoding: "utf8" });
  assert(extracted.includes("România") && extracted.includes("țară"), "searchable Unicode PDF");
  assert(extracted.includes("English scanned invoice"), "searchable English text");

  // Rasterization at the same DPI confirms that the OCR layer is invisible.
  const before = path.join(browser.workDir, "ocr-before");
  const after = path.join(browser.workDir, "ocr-after");
  execFileSync("pdftoppm", ["-r", "72", "-png", "-singlefile", scan, before], { stdio: "pipe" });
  execFileSync("pdftoppm", ["-r", "72", "-png", "-singlefile", output, after], { stdio: "pipe" });
  assert((await readFile(before + ".png")).equals(await readFile(after + ".png")), "OCR must preserve page appearance");
  await expectTelemetry(browser, "ocr", romanianRequestStart);
  // Reprocessing an already searchable PDF in mixed-language mode must
  // preserve the existing text layer and still export OCR text.
  const searchable = path.join(browser.workDir, "searchable.pdf");
  const originalBytes = await readFile(output);
  await writeFile(searchable, originalBytes);
  await browser.navigate("/merge", "#operation");
  await browser.navigate("/ocr", "#ocr-language");
  await browser.selectFiles([searchable]);
  await browser.evaluate(`(() => {
    const field = document.querySelector("#ocr-language");
    field.value = "ron_eng";
    field.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  const mixedRequestStart = browser.requests.length;
  await browser.click(".process-button:not(.account-submit)");
  await browser.waitForExpression("document.body.innerText.includes('Text existent păstrat')", "existing text preservation", 180_000);
  const mixed = await readFile(await browser.download("ocr-text.txt"), "utf8");
  assert(mixed.includes("România") && mixed.includes("English scanned invoice"), "mixed OCR text");
  assert((await readFile(await browser.download("ocr-1.pdf"))).equals(originalBytes), "no duplicate OCR layer");
  await expectTelemetry(browser, "ocr", mixedRequestStart);

  await browser.navigate("/merge", "#operation");
  await browser.navigate("/ocr", "#ocr-language");
  await browser.selectFiles([scan]);
  await browser.evaluate(`(() => {
    const field = document.querySelector("#ocr-language");
    field.value = "eng";
    field.dispatchEvent(new Event("change", { bubbles: true }));
  })()`);
  await browser.click("#ocr-searchable");
  const englishRequestStart = browser.requests.length;
  await browser.click(".process-button:not(.account-submit)");
  await browser.waitForExpression("document.body.innerText.includes('Export text')", "English text-only OCR", 180_000);
  const english = await readFile(await browser.download("ocr-text.txt"), "utf8");
  assert(english.includes("English scanned invoice"), "English OCR");
  assert(await browser.evaluate("!document.querySelector('a[download=\"ocr-1.pdf\"]')"), "text-only OCR must not create PDF output");
  await expectTelemetry(browser, "ocr", englishRequestStart);
  console.log("Romanian, English and mixed OCR, UTF-8 export and preserved searchable PDF passed");
}

export async function testPdf(browser) {
  const original = path.join(browser.workDir, "original.pdf");
  const revised = path.join(browser.workDir, "revised.pdf");
  const labels = ["Original Page One", "Shared Page Two", "Shared Page Three"];
  await writeFile(original, makePdf(labels));
  await writeFile(revised, makePdf(["Revised Page One", ...labels.slice(1)]));

  const requestStart = browser.requests.length;
  await browser.navigate("/compare", "#compare-dpi");
  assert(await browser.evaluate("window.crossOriginIsolated && window.isSecureContext"));
  await browser.selectFiles([original, revised]);
  await browser.click(".process-button:not(.account-submit)");
  await browser.waitForExpression(
    "document.body.innerText.includes('Diferențe vizuale detectate') && document.body.innerText.includes('1/3 pagini modificate')",
    "visual diff report",
  );
  await browser.waitForExpression("document.querySelectorAll('.download-list img').length === 3", "diff images");
  for (let index = 0; index < 3; index++) {
    const image = `document.querySelectorAll('.download-list img')[${index}]`;
    await browser.evaluate(`${image}.scrollIntoView()`);
    await browser.waitForExpression(`${image}.complete && ${image}.naturalWidth > 0`, `diff preview ${index + 1}`);
  }
  const png = await readFile(await browser.download("diff-page-1.png"));
  assert(png.subarray(0, 8).equals(Buffer.from([137, 80, 78, 71, 13, 10, 26, 10])), "diff PNG signature");
  await expectTelemetry(browser, "compare", requestStart);
  const zipRequestStart = browser.requests.length;
  await browser.clickText("Creează arhivă .zip");
  const zip = await readFile(await browser.download("compare-archive.zip"));
  assert(zip.subarray(0, 4).equals(Buffer.from([80, 75, 3, 4])), "ZIP signature");
  for (let page = 1; page <= 3; page++) {
    assert(zip.includes(Buffer.from(`diff-page-${page}.png`)), `ZIP page ${page}`);
  }
  await expectTelemetry(browser, "bundle_zip", zipRequestStart);
  console.log("PDF comparison, previews and ZIP export passed");

  await browser.navigate("/n-up", "#nup-grid");
  await browser.selectFiles([original]);
  const nupRequestStart = browser.requests.length;
  await browser.click(".process-button:not(.account-submit)");
  const imposed = await browser.download("nup-1.pdf");
  execFileSync("qpdf", ["--check", imposed], { stdio: "pipe" });
  const extracted = execFileSync("pdftotext", ["-layout", imposed, "-"], { encoding: "utf8" });
  for (const label of labels) assert(extracted.includes(label), `N-Up preserves ${label}`);
  await browser.clickText("Previzualizează PDF");
  await browser.waitForExpression(
    "document.querySelector('.output-preview-box img')?.naturalWidth > 0 && document.querySelector('.output-preview-box').innerText.includes('1 / 2')",
    "N-Up output preview with two sheets",
  );
  await expectTelemetry(browser, "nup", nupRequestStart);
  console.log("Vector N-Up, text extraction and output preview passed");

  await browser.clickText("Semne de carte", ".chain-bar button");
  await browser.waitForExpression("!!document.querySelector('#bookmark-entries')", "bookmark chaining");
  await browser.fill("#bookmark-entries", "0 | 1 | Introducere ș și ț\n1 | 2 | Capitole");
  const bookmarksRequestStart = browser.requests.length;
  await browser.click(".process-button:not(.account-submit)");
  const bookmarked = await browser.download("bookmarks-1.pdf");
  execFileSync("qpdf", ["--check", bookmarked], { stdio: "pipe" });
  const result = JSON.parse(execFileSync("qpdf", ["--json", bookmarked], { encoding: "utf8" }));
  assert.equal(result.outlines[0].title, "Introducere ș și ț");
  assert.equal(result.outlines[0].kids[0].title, "Capitole");
  assert.equal(result.outlines[0].kids[0].destpageposfrom1, 2);
  await expectTelemetry(browser, "set_bookmarks", bookmarksRequestStart);
  console.log("Chained Unicode bookmark PDF passed");
  await testOcr(browser);

  await browser.waitFor(() => {
    return browser.requests.slice(requestStart).filter(
      (request) => request.url === browser.origin + "/api/v1/telemetry/pdf-operations" &&
        request.method === "POST" && request.status === 202,
    ).length >= 8;
  }, "PDF operation telemetry");
  const requests = browser.requests.slice(requestStart);
  for (const request of requests) {
    if (/^https?:/.test(request.url)) {
      assert(new URL(request.url).origin === browser.origin, "external PDF request");
    }
    if (request.method === "POST") {
      assert(request.url === browser.origin + "/api/v1/telemetry/pdf-operations", "unexpected PDF POST");
      const payload = JSON.parse(request.postData);
      assert.deepEqual(Object.keys(payload).sort(), ["duration_ms", "operation", "status"]);
    }
  }
  console.log("Local PDF privacy and bounded telemetry passed");
}
