import assert from "node:assert/strict";
import { Chrome } from "./chrome.mjs";
import { testPdf } from "./pdf.mjs";
import { testAuth } from "./auth.mjs";

const [origin, workDir] = process.argv.slice(2);
assert(origin && workDir, "usage: run.mjs <localhost origin> <temporary working directory>");
const parsedOrigin = new URL(origin);
assert(parsedOrigin.hostname === "localhost" && parsedOrigin.protocol === "http:", "use an isolated loopback test stack");

const browser = await Chrome.launch(origin, workDir);
try {
  await testPdf(browser);
  await testAuth(browser);
  assert.equal(browser.exceptions.length, 0, "uncaught browser JavaScript exceptions");
  assert.equal(browser.cspViolations.length, 0, "CSP violations");
  console.log("Browser E2E tests passed");
} finally {
  await browser.close();
}
