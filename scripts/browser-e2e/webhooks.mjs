import assert from "node:assert/strict";
import { createHmac, randomUUID } from "node:crypto";
import { sql, uuid, saveStorageFixture } from "./storage.mjs";

const endpoint = process.env.E2E_WEBHOOK_ORIGIN;
const control = process.env.E2E_WEBHOOK_CONTROL;
const controlToken = process.env.E2E_WEBHOOK_CONTROL_TOKEN;

function api(origin, token) {
  return (route = "", options = {}) => fetch(`${origin}/api/v1/webhooks${route}`, {
    ...options,
    headers: { ...(token ? { authorization: `Bearer ${token}` } : {}), ...options.headers },
    signal: AbortSignal.timeout(20_000),
  });
}

async function status(response, expected) {
  assert.equal(response.status, expected, `webhook response status, expected ${expected}`);
  assert.equal(response.headers.get("cache-control"), "no-store");
  return response;
}

function create(url, key = randomUUID()) {
  return { method: "POST", headers: { "content-type": "application/json", "idempotency-key": key }, body: JSON.stringify({ target_url: url }) };
}

function test(key = randomUUID()) {
  return { method: "POST", headers: { "idempotency-key": key } };
}

async function config(path, mode, secret) {
  const response = await fetch(`${control}/control/config`, { method: "POST", headers: { authorization: `Bearer ${controlToken}`, "content-type": "application/json" }, body: JSON.stringify({ path, mode, secret }) });
  assert.equal(response.status, 204, "receiver configuration");
}

async function receiverState(path) {
  const response = await fetch(`${control}/control/state?path=${encodeURIComponent(path)}`, { headers: { authorization: `Bearer ${controlToken}` } });
  assert.equal(response.status, 200);
  return response.json();
}

async function waitFor(check, label, timeout = 25_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    const result = await check();
    if (result) return result;
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  assert.fail(label);
}

const deliveryStatus = (id) => sql(`SELECT status || '|' || attempts FROM webhook_deliveries WHERE id = '${uuid(id)}'`);
const waitStatus = (id, value) => waitFor(() => deliveryStatus(id) === value, `delivery ${id} did not reach ${value}`);

async function queue(client, id, key = randomUUID()) {
  return (await (await status(await client(`/${id}/test`, test(key)), 202)).json()).event_id;
}

async function verifyReplay(path, secret, attempt) {
  const headers = { "content-type": "application/json", "webhook-id": attempt.id, "idempotency-key": attempt.id, "webhook-timestamp": attempt.timestamp, "webhook-signature": attempt.signature };
  const effects = (await receiverState(path)).effects.length;
  const replay = await fetch(control + path, { method: "POST", headers, body: attempt.raw });
  assert.equal(replay.status, 204, "acknowledge a valid duplicate without an effect");
  const tampered = await fetch(control + path, { method: "POST", headers, body: attempt.raw + " " });
  assert.equal(tampered.status, 401, "exact raw payload is authenticated");
  const old = String(Math.floor(Date.now() / 1000) - 600);
  const signature = createHmac("sha256", Buffer.from(secret, "base64url")).update(`${old}.${attempt.id}.`).update(attempt.raw).digest("hex");
  const stale = await fetch(control + path, { method: "POST", headers: { ...headers, "webhook-timestamp": old, "webhook-signature": `v1=${signature}` }, body: attempt.raw });
  assert.equal(stale.status, 401, "valid but stale signature is rejected");
  assert.equal((await receiverState(path)).effects.length, effects);
}

export async function testWebhookUnverified(browser, session) {
  await status(await api(browser.origin)(), 401);
  const client = api(browser.origin, session.access_token);
  await status(await client(), 403);
  await status(await client("", create(`${endpoint}/hooks/alice`)), 403);
}

export async function testWebhookApi(browser, alice, bob) {
  const a = api(browser.origin, alice.access_token);
  const b = api(browser.origin, bob.access_token);
  const url = `${endpoint}/hooks/alice`;
  const key = randomUUID();
  const settings = await (await status(await a(), 200)).json();
  assert.equal(settings.subscription, null);
  assert(settings.allowed_origins.includes(endpoint));
  await status(await a("", create("http://127.0.0.1/")), 400);
  await status(await a("", create(`${url}?secret=invalid`)), 400);
  await status(await a("", { ...create(url), headers: { "content-type": "application/json" } }), 400);

  // A DNS name on the HTTPS allowlist still cannot reach a private address.
  const blocked = await (await status(await a("", create("https://webhook-receiver.example.test/blocked")), 201)).json();
  const blockedEvent = await queue(a, blocked.subscription.id);
  await waitStatus(blockedEvent, "dead|1");
  const blockedDelivery = (await (await status(await a("/deliveries"), 200)).json()).find(item => item.id === blockedEvent);
  assert.equal(blockedDelivery.last_error, "destination");
  await status(await a(`/${blocked.subscription.id}`, { method: "DELETE" }), 204);

  const created = await (await status(await a("", create(url, key)), 201)).json();
  const id = created.subscription.id;
  assert.equal(Buffer.from(created.signing_secret, "base64url").length, 32);
  const duplicate = await (await status(await a("", create(url, key)), 201)).json();
  assert.deepEqual(duplicate, created);
  await status(await a("", create(url)), 409);
  await status(await a("", create(`${endpoint}/hooks/other`, key)), 409);
  assert(!JSON.stringify(await (await status(await a(), 200)).json()).includes(created.signing_secret));
  await config("/hooks/alice", "first-retry", created.signing_secret);
  const bobCreated = await (await status(await b("", create(`${endpoint}/hooks/bob`)), 201)).json();
  assert.notEqual(bobCreated.signing_secret, created.signing_secret);
  await config("/hooks/bob", "success", bobCreated.signing_secret);
  await status(await b(`/${id}`, { method: "DELETE" }), 404);
  await status(await b(`/${id}/test`, test()), 404);
  assert.deepEqual(await (await status(await b("/deliveries"), 200)).json(), []);

  const testKey = randomUUID();
  const event = await queue(a, id, testKey);
  assert.equal(await queue(a, id, testKey), event, "same API idempotency key returns the original event");
  await waitStatus(event, "queued|1");
  assert.equal(sql(`SELECT available_at > now() FROM webhook_deliveries WHERE id = '${uuid(event)}'`), "t", "retry scheduled with backoff");
  await waitStatus(event, "sent|2");
  const retried = await receiverState("/hooks/alice");
  const attempts = retried.attempts.filter(item => item.id === event);
  assert.equal(attempts.length, 2);
  assert.equal(attempts[0].raw, attempts[1].raw, "stable bytes across retries");
  assert.notEqual(attempts[0].signature, attempts[1].signature, "fresh timestamp and signature for retry");
  assert.equal(retried.effects.filter(item => item.id === event).length, 1);
  await verifyReplay("/hooks/alice", created.signing_secret, attempts[1]);

  // Simulate a process crash after a delivery but before the success update.
  sql(`UPDATE webhook_deliveries SET status = 'processing', claim_id = gen_random_uuid(), lease_until = now() - interval '1 second', finished_at = NULL WHERE id = '${uuid(event)}'`);
  await waitStatus(event, "sent|3");
  assert.equal((await receiverState("/hooks/alice")).effects.filter(item => item.id === event).length, 1);

  await config("/hooks/alice", "redirect");
  const redirected = await queue(a, id);
  await waitStatus(redirected, "dead|1");
  assert.equal((await receiverState("/hooks/alice")).trapHits, 0, "redirect must not be followed");
  await config("/hooks/alice", "always-retry");
  const exhausted = await queue(a, id);
  for (let attempt = 1; attempt < 6; attempt++) {
    await waitStatus(exhausted, `queued|${attempt}`);
    // Advance the backoff for this fixture instead of sleeping several minutes.
    sql(`UPDATE webhook_deliveries SET available_at = now() WHERE id = '${uuid(exhausted)}' AND status = 'queued'`);
  }
  await waitStatus(exhausted, "dead|6");
  await config("/hooks/alice", "success");

  const saved = await saveStorageFixture(browser, alice);
  const removed = await fetch(`${browser.origin}/api/v1/storage/objects/${saved.id}`, { method: "DELETE", headers: { authorization: `Bearer ${alice.access_token}` } });
  assert.equal(removed.status, 204);
  await waitFor(async () => {
    const { effects } = await receiverState("/hooks/alice");
    const events = effects.filter(item => item.object_id === saved.id);
    if (events.length < 2) return false;
    assert.deepEqual(events.map(item => item.type).sort(), ["pdf.deleted", "pdf.saved"]);
    for (const item of events) assert.deepEqual(Object.keys(item).sort(), ["created_at", "id", "object_id", "type", "version"]);
    return true;
  }, "storage state transitions must deliver signed metadata-only events");
  const bobDelivery = await receiverState("/hooks/bob");
  assert.deepEqual(bobDelivery.effects, []);
  assert.deepEqual(await (await status(await b("/deliveries"), 200)).json(), []);
  const off = await fetch(`${browser.origin}/api/v1/storage/settings`, { method: "PUT", headers: { authorization: `Bearer ${alice.access_token}`, "content-type": "application/json" }, body: JSON.stringify({ enabled: false }) });
  assert.equal(off.status, 202);
  await status(await a(`/${id}`, { method: "DELETE" }), 204);
  assert.deepEqual(await (await status(await a("/deliveries"), 200)).json(), []);
  console.log("Signed webhooks: authorization, DNS/redirect protection, idempotency, replay rejection, retry, lease recovery, dead letters and PDF events passed");
  return bobCreated.subscription.id;
}

export async function startWebhookUi(browser) {
  await browser.waitForExpression("!!document.querySelector('#webhook-url')", "webhook settings for verified account");
  await browser.fill("#webhook-url", `${endpoint}/hooks/browser`);
  await browser.click("#webhook-create");
  await browser.waitForExpression("!!document.querySelector('#webhook-secret')", "one-time signing secret returned");
  const secret = await browser.evaluate("document.querySelector('#webhook-secret').value");
  await config("/hooks/browser", "success", secret);
  await browser.click("#webhook-test");
  const event = await waitFor(async () => (await receiverState("/hooks/browser")).effects.find(item => item.type === "webhook.test"), "browser test event delivered");
  await waitStatus(event.id, "sent|1");
  await browser.clickText("Actualizează livrările", "#webhook-panel button");
  await browser.waitForExpression("document.querySelector('#webhook-deliveries')?.textContent.includes('Livrat')", "delivery status visible in browser");
}

export async function finishWebhookUi(browser) {
  await waitFor(async () => {
    const { effects } = await receiverState("/hooks/browser");
    return effects.some(item => item.type === "pdf.saved") && effects.some(item => item.type === "pdf.deleted");
  }, "browser PDF save and deletion triggered webhook events");
  await browser.click("#webhook-delete");
  await browser.waitForExpression("!!document.querySelector('#webhook-url') && !document.querySelector('#webhook-secret')", "webhook revoked in browser");
  console.log("Browser webhook activation, signing secret, test delivery and revocation passed");
}

export async function verifyWebhookAccountDeletion(subscription, file) {
  assert.equal(sql(`SELECT count(*) FROM webhook_subscriptions WHERE id = '${uuid(subscription)}'`), "0");
  assert.equal(sql(`SELECT count(*) FROM webhook_deliveries WHERE subscription_id = '${uuid(subscription)}'`), "0");
  const { effects } = await receiverState("/hooks/bob");
  assert(!effects.some(item => item.type === "pdf.deleted" && item.object_id === file.id), "no notification after account deletion");
  console.log("Account deletion revoked webhook subscription and pending deliveries");
}
