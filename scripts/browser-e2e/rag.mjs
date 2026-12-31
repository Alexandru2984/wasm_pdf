import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fixtureCalls } from "./ai.mjs";
import { sql, uuid } from "./storage.mjs";

function client(browser, session, service = "rag") {
  return (route, options = {}) => fetch(`${browser.origin}/api/v1/${service}${route}`, {
    ...options,
    headers: { ...(session ? { authorization: `Bearer ${session.access_token}` } : {}), ...options.headers },
    signal: AbortSignal.timeout(55_000),
  });
}

async function status(response, expected) {
  if (response.status !== expected) assert.fail(`RAG response ${response.status}, expected ${expected}: ${await response.text()}`);
  assert.equal(response.headers.get("cache-control"), "no-store");
  return response;
}

const json = (method, body, headers = {}) => ({
  method, headers: { "content-type": "application/json", ...headers }, body: JSON.stringify(body),
});
const search = (question, document_ids = []) => json("POST", { question, document_ids });
const answer = (source_ids, overrides = {}) => json("POST", {
  provider: "openai", model: "fixture-model", consent: true, question: "Original Page One", source_ids, ...overrides,
}, { "idempotency-key": randomUUID() });

async function document(browser, session, variant) {
  const storage = client(browser, session, "storage");
  const filename = `${variant.toLowerCase()}.pdf`;
  const bytes = await readFile(path.join(browser.workDir, filename));
  const sha256 = createHash("sha256").update(bytes).digest("hex");
  await status(await storage("/settings", json("PUT", { enabled: true })), 204);
  const object = await (await status(await storage("/objects", {
    method: "POST",
    headers: { "content-type": "application/pdf", "x-pdf-filename": Buffer.from(filename).toString("base64url"), "x-pdf-sha256": sha256 },
    body: bytes,
  }), 201)).json();
  return { ...object, bytes, payload: { sha256, consent: true, pages: [`${variant} Page One`, "Shared Page Two", "Shared Page Three"].map((text, index) => ({ page_number: index + 1, text })) } };
}

export async function testRagUnverified(browser, session) {
  await status(await client(browser)("/settings"), 401);
  await status(await client(browser, session)("/settings"), 403);
  await status(await client(browser, session)("/search", search("page")), 403);
}

export async function testRagApi(browser, alice, bob) {
  const a = client(browser, alice);
  const b = client(browser, bob);
  const baseline = (await fixtureCalls()).length;
  const settings = await (await status(await a("/settings"), 200)).json();
  assert.equal(settings.max_sources, 6);
  assert.equal(settings.max_pages, 128);
  const original = await document(browser, alice, "Original");
  const revised = await document(browser, bob, "Revised");
  const index = (id) => `/documents/${id}/index`;
  const pdf = (id) => `/documents/${id}/pdf`;
  const download = await status(await a(pdf(original.id)), 200);
  assert.equal(download.headers.get("x-pdf-sha256"), original.sha256);
  assert(Buffer.from(await download.arrayBuffer()).equals(original.bytes));
  await status(await b(pdf(original.id)), 404);
  await status(await b(index(original.id), json("PUT", original.payload)), 404);
  await status(await a(index(original.id), json("PUT", { ...original.payload, consent: false })), 400);
  await status(await a(index(original.id), json("PUT", { ...original.payload, sha256: "0".repeat(64) })), 409);
  await status(await a(index(original.id), json("PUT", { ...original.payload, pages: [{ page_number: 2, text: "invalid" }] })), 400);
  await status(await a(index(original.id), json("PUT", { ...original.payload, pages: [{ page_number: 1, text: " " }] })), 422);
  const indexed = await (await status(await a(index(original.id), json("PUT", original.payload)), 200)).json();
  assert.equal(indexed.page_count, 3);
  assert.equal(indexed.chunk_count, 3);
  await status(await b(index(revised.id), json("PUT", revised.payload)), 200);
  assert.deepEqual((await (await status(await a("/documents"), 200)).json()).map(doc => doc.id), [original.id]);
  assert.deepEqual(await (await status(await a("/search", search("unfindablexyz")), 200)).json(), []);
  const matches = await (await status(await a("/search", search("Original Page One", [original.id])), 200)).json();
  assert(matches.length > 0 && matches.every(source => source.document_id === original.id));
  const first = matches.find(source => source.page_number === 1);
  assert.equal(first.excerpt, "Original Page One");
  const bobMatches = await (await status(await b("/search", search("Revised Page One")), 200)).json();
  assert(bobMatches.length > 0 && bobMatches.every(source => source.document_id === revised.id));
  await status(await b("/search", search("Original", [original.id])), 404);
  await status(await b("/answer", answer([first.id])), 404);
  await status(await a("/answer", answer([first.id], { consent: false })), 400);
  assert.equal((await fixtureCalls()).length, baseline, "indexing and search must never contact AI");

  // A reindex atomically invalidates all previously previewed source IDs.
  await status(await a(index(original.id), json("PUT", original.payload)), 200);
  await status(await a("/answer", answer([first.id])), 404);
  const sources = await (await status(await a("/search", search("Original")), 200)).json();
  assert.equal(sources.length, 1);
  const source = sources[0];
  const response = await (await status(await a("/answer", answer([source.id])), 200)).json();
  assert.equal(response.status, "complete");
  assert.match(response.answer, /\[S1\]/);
  assert.deepEqual(response.citations, [{ label: "S1", ...source }]);
  const invalid = await status(await a("/answer", answer([source.id], { question: "fixture:invalid-citation" })), 502);
  assert(!JSON.stringify(await invalid.json()).includes("S99"));
  const absent = await (await status(await a("/answer", answer([source.id], { question: "fixture:no-evidence" })), 200)).json();
  assert.equal(absent.status, "no_evidence");
  assert.deepEqual(absent.citations, []);
  const calls = (await fixtureCalls()).slice(baseline);
  assert.equal(calls.length, 3);
  assert.deepEqual(calls[0].input, { question: "Original Page One", sources: [{ label: "S1", page_number: 1, excerpt: "Original Page One" }] });
  assert(calls.every(call => !JSON.stringify(call).includes(original.id) && !JSON.stringify(call).includes(original.filename)));
  assert.equal((await (await status(await a("/settings"), 200)).json()).ai.remaining_requests, settings.ai.remaining_requests - 3);

  await status(await b(index(original.id), { method: "DELETE" }), 404);
  await status(await a(index(original.id), { method: "DELETE" }), 204);
  assert.equal((await (await status(await a("/documents"), 200)).json())[0].chunk_count, null);
  await status(await a(index(original.id), json("PUT", original.payload)), 200);
  const revoked = (await (await status(await a("/search", search("Original")), 200)).json())[0];
  const storage = client(browser, alice, "storage");
  await status(await storage(`/objects/${original.id}`, { method: "DELETE" }), 204);
  assert.equal(sql(`SELECT count(*) FROM rag_chunks WHERE object_id = '${uuid(original.id)}'`), "0");
  assert.deepEqual(await (await status(await a("/search", search("Original")), 200)).json(), []);
  await status(await a("/answer", answer([revoked.id])), 404);
  const expired = await document(browser, alice, "Original");
  await status(await a(index(expired.id), json("PUT", expired.payload)), 200);
  const oldSource = (await (await status(await a("/search", search("Original")), 200)).json())[0];
  sql(`UPDATE storage_objects SET created_at = now() - interval '8 days', expires_at = now() - interval '1 second' WHERE id = '${uuid(expired.id)}'`);
  await status(await a(pdf(expired.id)), 404);
  assert.deepEqual(await (await status(await a("/search", search("Original")), 200)).json(), []);
  await status(await a("/answer", answer([oldSource.id])), 404);
  const retained = await document(browser, alice, "Original");
  await status(await a(index(retained.id), json("PUT", retained.payload)), 200);
  await status(await storage("/settings", json("PUT", { enabled: false })), 202);
  assert.equal(sql(`SELECT count(*) FROM rag_chunks WHERE object_id IN ('${uuid(expired.id)}', '${uuid(retained.id)}')`), "0");
  assert.deepEqual(await (await status(await a("/documents"), 200)).json(), []);
  assert.equal((await fixtureCalls()).length, baseline + 3);
  console.log("Private RAG PDF integrity, consent, tenant isolation, local search, structured citations, reindex and immediate revocation passed");
  return revised.id;
}

export async function testRagUi(browser) {
  const baseline = (await fixtureCalls()).length;
  await browser.waitForExpression("!!document.querySelector('#rag-panel')", "private RAG panel");
  await browser.click("#history-toggle");
  await browser.waitForExpression("document.querySelector('#history-toggle')?.textContent.includes('Dezactivează')", "history enabled for RAG");
  await browser.click('a[href="/rotate"]');
  await browser.selectFiles([path.join(browser.workDir, "original.pdf")]);
  await browser.click(".process-button:not(.account-submit)");
  await browser.waitForExpression("!!document.querySelector('.history-save:not(:disabled)')", "local document ready");
  await browser.click(".history-save");
  await browser.waitForExpression("!!document.querySelector('.rag-prepare:not(:disabled)')", "RAG sees newly saved PDF");
  await browser.click(".rag-prepare");
  await browser.waitForExpression("document.querySelector('#rag-prepared')?.textContent.includes('Original Page One')", "local page extraction and preview");
  assert(await browser.evaluate("document.querySelector('#rag-index').disabled"));
  assert.equal((await fixtureCalls()).length, baseline);
  await browser.click("#rag-index-consent");
  await browser.click("#rag-index");
  await browser.waitForExpression("!!document.querySelector('.rag-delete-index:not(:disabled)')", "index persisted");
  await browser.fill("#rag-question", "Original Page One");
  await browser.click("#rag-search");
  await browser.waitForExpression("document.querySelector('#rag-sources')?.textContent.includes('Original Page One') && !document.querySelector('#rag-search').disabled", "indexed fragments");
  assert(await browser.evaluate("document.querySelector('#rag-answer').disabled && !document.querySelector('#rag-answer-consent').checked"));
  assert.equal((await fixtureCalls()).length, baseline);
  await browser.click("#rag-answer-consent");
  const sourceCount = await browser.evaluate("document.querySelectorAll('.rag-source-check').length");
  assert(sourceCount >= 2);
  await browser.click(".rag-source:nth-child(2) .rag-source-check");
  assert(await browser.evaluate("document.querySelector('#rag-answer').disabled && !document.querySelector('#rag-answer-consent').checked"));
  await browser.click("#rag-answer-consent");
  await browser.click("#rag-answer");
  await browser.waitForExpression("document.querySelector('#rag-citations')?.textContent.includes('[S1]') && !document.querySelector('#rag-search').disabled", "answer with source citation");
  assert.match(await browser.evaluate("document.querySelector('#rag-citations').textContent"), /pagina 1/);
  const calls = (await fixtureCalls()).slice(baseline);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].input.sources.length, sourceCount - 1);
  assert(calls[0].input.sources.some(source => source.page_number === 1 && source.excerpt.includes("Original Page One")));
  await browser.clickText("Pregătește PDF sursă", "#rag-citations button");
  await browser.waitForExpression("!!document.querySelector('#rag-citations a[rel]')", "verified citation PDF link");
  const url = await browser.evaluate("document.querySelector('#rag-citations a[rel]').href");
  assert.equal((await fetch(url)).status, 200);
  await browser.click(".rag-delete-index");
  await browser.waitForExpression("!document.querySelector('.rag-delete-index') && !document.querySelector('#rag-citations')", "index and visible citations cleared");
  await browser.click("#history-toggle");
  await browser.waitForExpression("document.querySelector('#history-toggle')?.textContent.includes('Activează')", "RAG history revoked");
  console.log("Browser RAG local extraction, two explicit consents, search, citations, source PDF and index removal passed");
}

export function verifyRagAccountDeletion(documentId) {
  assert.equal(sql(`SELECT count(*) FROM rag_documents WHERE object_id = '${uuid(documentId)}'`), "0");
  assert.equal(sql(`SELECT count(*) FROM rag_chunks WHERE object_id = '${uuid(documentId)}'`), "0");
  console.log("Account deletion cascaded through private RAG index");
}
