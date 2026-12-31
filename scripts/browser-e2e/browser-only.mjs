import assert from "node:assert/strict";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { Chrome } from "./chrome.mjs";
import { makePdf } from "./pdf.mjs";

const [origin, workDir] = process.argv.slice(2);
assert(origin && workDir, "Usage: node browser-only.mjs <origin> <temporary-work-dir>");
const first = path.join(workDir, "input-a.pdf");
const second = path.join(workDir, "input-b.pdf");
await writeFile(first, makePdf(["Synthetic first", "Synthetic second"]));
await writeFile(second, makePdf(["Synthetic third"]));

const browser = await Chrome.launch(origin, workDir);
try {
  const operations = [
    ["/merge", [first, second]],
    ["/split", [first]],
    ["/compress", [first]],
    ["/pdf-to-images", [first]],
  ];
  for (const [route, files] of operations) {
    await browser.navigate(route, "#pdf-files");
    assert(await browser.evaluate("window.crossOriginIsolated && window.isSecureContext"));
    assert(await browser.evaluate("getComputedStyle(document.querySelector('.account-panel')).display === 'none'"));
    await browser.selectFiles(files);
    if (route === "/split" || route === "/pdf-to-images") {
      await browser.fill("#ranges", "1");
    }
    await browser.click(".process-button:not(.account-submit)");
    await browser.waitForExpression(
      "document.querySelector('.download-list a[download]') || document.querySelector('.notice.error')",
      `${route} result`,
    );
    const names = await browser.evaluate("[...document.querySelectorAll('.download-list a[download]')].map(a=>a.download)");
    assert(names.length, `${route} produced no download: ${await browser.evaluate("document.querySelector('.notice.error')?.textContent || ''")}`);
    const result = await browser.download(names[0]);
    if (route === "/pdf-to-images") {
      assert((await readFile(result)).subarray(0, 8).equals(Buffer.from([137, 80, 78, 71, 13, 10, 26, 10])));
    }
    await writeFile(path.join(workDir, `${route.slice(1)}.result`), names[0]);
    console.log(`${route}: downloaded ${names[0]}`);
  }
  assert.deepEqual(browser.cspViolations, [], "CSP violations");
  assert.deepEqual(browser.exceptions, [], "Browser exceptions");
  for (const request of browser.requests) {
    if (/^https?:/.test(request.url)) {
      assert.equal(new URL(request.url).origin, browser.origin, "external request");
    }
    if (request.method === "POST") {
      assert.equal(new URL(request.url).pathname, "/api/v1/telemetry/pdf-operations");
      assert.deepEqual(Object.keys(JSON.parse(request.postData)).sort(), ["duration_ms", "operation", "status"]);
    }
  }
  console.log("Browser isolation, hidden account panel and no external/document upload requests passed.");
} finally {
  await browser.close();
}
