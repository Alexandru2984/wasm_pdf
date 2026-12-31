import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { execFileSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import path from "node:path";

export function sql(statement) {
  assert.match(process.env.E2E_POSTGRES, /^wasm-pdf-browser-e2e-\d+-postgres$/);
  return execFileSync("docker", ["exec", process.env.E2E_POSTGRES, "psql", "-U", "pdf_editor", "-d", "pdf_editor", "-v", "ON_ERROR_STOP=1", "-Atc", statement], { encoding: "utf8" }).trim();
}

export function uuid(id) {
  assert.match(id, /^[0-9a-f-]{36}$/);
  return id;
}

function api(origin, token) {
  return (route, options = {}) => fetch(`${origin}/api/v1/storage${route}`, {
    ...options,
    headers: { ...(token ? { authorization: `Bearer ${token}` } : {}), ...options.headers },
    signal: AbortSignal.timeout(125_000),
  });
}

async function status(response, expected) {
  if (response.status !== expected) {
    assert.fail(`storage response ${response.status}, expected ${expected}: ${await response.text()}`);
  }
  assert.equal(response.headers.get("cache-control"), "no-store");
  return response;
}

const preference = (enabled) => ({ method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ enabled }) });
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
const upload = (bytes, checksum = digest(bytes)) => ({
  method: "POST",
  headers: { "content-type": "application/pdf", "x-pdf-filename": Buffer.from("Știință.pdf").toString("base64url"), "x-pdf-sha256": checksum },
  body: bytes,
});

async function signedUrl(client, id) {
  const { url, expires_in } = await (await status(await client(`/objects/${id}/download`), 200)).json();
  assert.equal(expires_in, 60);
  assert.equal(new URL(url).searchParams.get("X-Amz-Expires"), "60");
  return url;
}

async function waitRemoved(url, id) {
  for (let attempt = 0; attempt < 50; attempt++) {
    const response = await fetch(url, { signal: AbortSignal.timeout(5000) });
    if (response.status === 404 && sql(`SELECT count(*) FROM storage_objects WHERE id = '${uuid(id)}'`) === "0") return;
    await response.body?.cancel();
    await new Promise(resolve => setTimeout(resolve, 1000));
  }
  assert.fail("storage object was not removed and verified");
}

export async function testStorageApi(browser, alice, bob) {
  const a = api(browser.origin, alice.access_token);
  const b = api(browser.origin, bob.access_token);
  const bytes = await readFile(path.join(browser.workDir, "original.pdf"));
  await status(await api(browser.origin)("/settings"), 401);
  await status(await a("/settings"), 403);
  await status(await a("/settings", preference(true)), 403);
  // The account fixtures have no mail transport. Simulate completed email verification.
  sql(`UPDATE users SET email_verified_at = now() WHERE id IN ('${uuid(alice.user.id)}', '${uuid(bob.user.id)}')`);
  assert.equal((await (await status(await a("/settings"), 200)).json()).enabled, false);
  await status(await a("/objects", upload(bytes)), 403);
  await status(await a("/settings", preference(true)), 204);
  await status(await b("/settings", preference(true)), 204);
  await status(await a("/objects", upload(bytes, "0".repeat(64))), 400);
  const oversized = Buffer.alloc(32 * 1024 * 1024 + 1, 0x20);
  assert.equal((await a("/objects", upload(oversized))).status, 413);
  // Pending reservations count against quota even before an object is available.
  const accountId = uuid(alice.user.id);
  sql(`INSERT INTO storage_objects (id, owner_id, filename, size_bytes, sha256, state, expires_at, cleanup_after) SELECT gen_random_uuid(), '${accountId}', 'quota-fixture.pdf', 33554432, repeat('0',64), 'uploading', now() + interval '7 days', now() + interval '15 minutes' FROM generate_series(1,4)`);
  await status(await a("/objects", upload(bytes)), 409);
  sql(`DELETE FROM storage_objects WHERE owner_id = '${accountId}' AND filename = 'quota-fixture.pdf'`);

  const saved = await (await status(await a("/objects", upload(bytes)), 201)).json();
  assert.equal(saved.sha256, digest(bytes));
  assert.equal(saved.filename, "Știință.pdf");
  assert.deepEqual(await (await status(await b("/objects"), 200)).json(), []);
  await status(await b(`/objects/${saved.id}/download`), 404);
  await status(await b(`/objects/${saved.id}`, { method: "DELETE" }), 404);
  const url = await signedUrl(a, saved.id);
  const unsigned = new URL(url); unsigned.search = "";
  assert.equal((await fetch(unsigned)).status, 403, "private object must require a signature");
  const downloaded = await fetch(url);
  assert.equal(downloaded.status, 200);
  assert.match(downloaded.headers.get("content-disposition"), /attachment/);
  assert(Buffer.from(await downloaded.arrayBuffer()).equals(bytes));
  await status(await a(`/objects/${saved.id}`, { method: "DELETE" }), 204);
  await waitRemoved(url, saved.id);

  const multipartBytes = Buffer.concat([bytes, Buffer.alloc(9 * 1024 * 1024, 0x20)]);
  const multipart = await (await status(await a("/objects", upload(multipartBytes)), 201)).json();
  const multipartUrl = await signedUrl(a, multipart.id);
  assert.equal(digest(Buffer.from(await (await fetch(multipartUrl)).arrayBuffer())), digest(multipartBytes));
  // Retention is tested using an expired fixture rather than waiting seven days.
  sql(`UPDATE storage_objects SET created_at = now() - interval '8 days', expires_at = now() - interval '1 second' WHERE id = '${uuid(multipart.id)}'`);
  assert.deepEqual(await (await status(await a("/objects"), 200)).json(), []);
  await status(await a(`/objects/${multipart.id}/download`), 404);
  const bobObject = await (await status(await b("/objects", upload(bytes)), 201)).json();
  const bobUrl = await signedUrl(b, bobObject.id);
  await status(await b("/settings", preference(false)), 202);
  assert.deepEqual(await (await status(await b("/objects"), 200)).json(), []);
  await status(await b(`/objects/${bobObject.id}/download`), 404);
  await Promise.all([waitRemoved(multipartUrl, multipart.id), waitRemoved(bobUrl, bobObject.id)]);
  await status(await a("/settings", preference(false)), 202);
  await status(await a(`/objects/${randomUUID()}/download`), 404);
  console.log("Private storage opt-in, SHA-256, tenant isolation, signed GET, multipart, retention and verified deletion passed");
}

export async function testStorageUi(browser) {
  await browser.waitForExpression("!!document.querySelector('#history-toggle')", "verified private history settings");
  await browser.click("#history-toggle");
  await browser.waitForExpression("document.querySelector('#history-toggle')?.textContent.includes('Dezactivează')", "history opt-in");
  await browser.click('a[href="/rotate"]');
  await browser.selectFiles([path.join(browser.workDir, "original.pdf")]);
  await browser.click(".process-button:not(.account-submit)");
  await browser.waitForExpression("!!document.querySelector('.history-save:not(:disabled)')", "local PDF ready for explicit storage");
  await browser.click(".history-save");
  await browser.waitForExpression("document.querySelector('#private-history')?.textContent.includes('PDF salvat în istoricul privat.')", "saved result in history");
  await browser.clickText("Pregătește descărcarea", "#private-history button");
  await browser.waitForExpression("!!document.querySelector('#private-history a[rel]')", "short-lived download link in UI");
  const url = await browser.evaluate("document.querySelector('#private-history a[rel]').href");
  assert.equal((await fetch(url)).status, 200);
  await browser.clickText("Șterge", "#private-history button");
  await browser.waitForExpression("document.querySelector('#private-history')?.textContent.includes('Istoricul este gol.')", "UI storage deleted");
  await browser.click("#history-toggle");
  await browser.waitForExpression("document.querySelector('#history-toggle')?.textContent.includes('Activează')", "UI history disabled");
  console.log("Browser private history opt-in, result upload, signed download and deletion passed");
}

export async function saveStorageFixture(browser, session) {
  const client = api(browser.origin, session.access_token);
  await status(await client("/settings", preference(true)), 204);
  const bytes = await readFile(path.join(browser.workDir, "original.pdf"));
  const file = await (await status(await client("/objects", upload(bytes)), 201)).json();
  return { id: file.id, url: await signedUrl(client, file.id) };
}

export async function verifyStorageAccountDeletion(file) {
  await waitRemoved(file.url, file.id);
  console.log("Account deletion removed private objects and verified absence");
}
