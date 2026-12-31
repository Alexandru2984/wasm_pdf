import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import path from "node:path";
import { sql, uuid } from "./storage.mjs";

const control = process.env.E2E_AI_CONTROL;
const controlToken = process.env.E2E_AI_CONTROL_TOKEN;

function api(origin, token) {
  return (route, options = {}) => fetch(`${origin}/api/v1/ai${route}`, {
    ...options,
    headers: { ...(token ? { authorization: `Bearer ${token}` } : {}), ...options.headers },
    signal: AbortSignal.timeout(55_000),
  });
}

async function status(response, expected) {
  assert.equal(response.status, expected, `AI response status, expected ${expected}`);
  assert.equal(response.headers.get("cache-control"), "no-store");
  return response;
}

function payload(overrides = {}) {
  return { provider: "openai", model: "fixture-model", consent: true, operation: "chat", text: "Document sintetic despre România.", prompt: "Question?", history: [], ...overrides };
}

function generate(overrides = {}, key = randomUUID()) {
  return { method: "POST", headers: { "content-type": "application/json", "idempotency-key": key }, body: JSON.stringify(payload(overrides)) };
}

export async function fixtureCalls() {
  const response = await fetch(`${control}/control/state`, { headers: { authorization: `Bearer ${controlToken}` }, signal: AbortSignal.timeout(5000) });
  assert.equal(response.status, 200);
  return (await response.json()).calls;
}

const day = "(now() AT TIME ZONE 'UTC')::date";
const globalRequests = () => Number(sql(`SELECT coalesce((SELECT requests FROM ai_daily_budget WHERE day = ${day}), 0)`));
const accountRequests = (user) => Number(sql(`SELECT count(*) FROM ai_requests WHERE user_id = '${uuid(user)}' AND day = ${day}`));

export async function testAiUnverified(browser, session) {
  await status(await api(browser.origin)("/settings"), 401);
  const client = api(browser.origin, session.access_token);
  await status(await client("/settings"), 403);
  await status(await client("/generate", generate()), 403);
  assert.deepEqual(await fixtureCalls(), []);
}

export async function testAiApi(browser, alice, bob) {
  const a = api(browser.origin, alice.access_token);
  const b = api(browser.origin, bob.access_token);
  const settings = await (await status(await a("/settings"), 200)).json();
  assert.equal(settings.provider, "openai");
  assert.equal(settings.model, "fixture-model");
  assert.equal(settings.remaining_requests, 12);
  assert(!("api_key" in settings));
  await status(await a("/generate", generate({ consent: false })), 400);
  await status(await a("/generate", generate({ provider: "invalid" })), 400);
  await status(await a("/generate", generate({ model: "invalid" })), 400);
  await status(await a("/generate", generate({ text: "ș".repeat(settings.max_context_bytes / 2 + 1) })), 400);
  await status(await a("/generate", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(payload()) }), 400);
  assert.equal(globalRequests(), 0);
  assert.deepEqual(await fixtureCalls(), []);

  // Simultaneous duplicate submissions reserve exactly one paid attempt.
  const sameKey = randomUUID();
  const duplicate = await Promise.all([0, 1].map(() => a("/generate", generate({ operation: "summarize", prompt: "One paragraph" }, sameKey))));
  assert.deepEqual(duplicate.map(response => response.status).sort(), [200, 409]);
  for (const response of duplicate) assert.equal(response.headers.get("cache-control"), "no-store");
  const summary = await duplicate.find(response => response.status === 200).json();
  assert.equal(summary.status, "complete");
  assert.match(summary.text, /^SUMMARY:/);
  assert.deepEqual(summary.usage, { input_tokens: 18, output_tokens: 7 });
  assert.equal(globalRequests(), 1);
  assert.equal(accountRequests(alice.user.id), 1);
  const rephrase = await (await status(await a("/generate", generate({ operation: "rephrase", prompt: "Formal" })), 200)).json();
  assert.match(rephrase.text, /^REPHRASE:/);
  const history = [{ question: "Earlier question", answer: "Earlier answer" }];
  const chat = await (await status(await a("/generate", generate({ history })), 200)).json();
  assert.match(chat.text, /^CHAT: .*history=1$/);
  assert(!chat.text.includes("private fixture reasoning"));

  // The same idempotency UUID belongs independently to Bob's account.
  await status(await b("/generate", generate({ operation: "summarize", prompt: "Bob only", text: "Bob synthetic text" }, sameKey)), 200);
  const partial = await (await status(await b("/generate", generate({ prompt: "fixture:partial" })), 200)).json();
  assert.equal(partial.status, "incomplete");
  assert.equal(partial.text, "Fixture partial answer");
  const refusal = await (await status(await b("/generate", generate({ prompt: "fixture:refusal" })), 200)).json();
  assert.equal(refusal.status, "refused");
  const malformed = await status(await b("/generate", generate({ prompt: "fixture:malformed" })), 502);
  assert(!JSON.stringify(await malformed.json()).includes("not JSON"));
  await status(await b("/generate", generate({ operation: "summarize", history })), 400);
  const calls = await fixtureCalls();
  assert.equal(calls.length, 7);
  assert(calls.slice(0, 3).every(call => call.safety_identifier === calls[0].safety_identifier));
  assert.notEqual(calls[3].safety_identifier, calls[0].safety_identifier);
  assert(!JSON.stringify(calls).includes(alice.user.id));
  assert(!JSON.stringify(calls).includes(bob.user.id));
  assert(!JSON.stringify(calls).includes(alice.user.email));
  assert.deepEqual(calls[2].input.prior_turns, history);
  assert.equal(calls[3].input.document_text, "Bob synthetic text");
  assert(calls.every(call => call.store === false && call.tools.length === 0));

  // Seed request counters only, then race two calls for the last account slot.
  const fixtureIds = Array.from({ length: 11 - accountRequests(bob.user.id) }, () => randomUUID());
  const values = fixtureIds.map(id => `('${uuid(bob.user.id)}','${uuid(id)}',${day})`).join(",");
  sql(`INSERT INTO ai_requests (user_id, request_id, day) VALUES ${values}`);
  const globalBefore = globalRequests();
  const race = await Promise.all([0, 1].map(() => b("/generate", generate({ prompt: "Last account slot" }))));
  assert.deepEqual(race.map(response => response.status).sort(), [200, 429]);
  assert.equal(accountRequests(bob.user.id), 12);
  assert.equal(globalRequests(), globalBefore + 1);
  assert.equal((await (await status(await b("/settings"), 200)).json()).remaining_requests, 0);
  sql(`DELETE FROM ai_requests WHERE user_id = '${uuid(bob.user.id)}' AND request_id IN (${fixtureIds.map(id => `'${uuid(id)}'`).join(",")})`);
  const previous = globalRequests();
  const before = accountRequests(bob.user.id);
  sql(`UPDATE ai_daily_budget SET requests = 30 WHERE day = ${day}`);
  await status(await b("/generate", generate()), 429);
  assert.equal(accountRequests(bob.user.id), before);
  assert.equal((await fixtureCalls()).length, 8);
  sql(`UPDATE ai_daily_budget SET requests = ${previous} WHERE day = ${day}`);
  console.log("AI authorization, explicit consent, provider contract, isolated account identity, idempotency, output handling and transactional budgets passed");
}

async function mode(browser, modeValue) {
  await browser.waitForExpression("!!document.querySelector('#ai-mode') && !document.querySelector('#ai-mode').disabled", "AI mode ready");
  await browser.evaluate(`(() => { const field = document.querySelector('#ai-mode'); field.value = ${JSON.stringify(modeValue)}; field.dispatchEvent(new Event('change', { bubbles: true })); })()`);
}

async function confirmSend(browser) {
  assert(await browser.evaluate("document.querySelector('#ai-send').disabled && !document.querySelector('#ai-consent').checked"));
  await browser.click("#ai-consent");
  await browser.click("#ai-send");
}

export async function testAiUi(browser) {
  await browser.waitForExpression("!!document.querySelector('#ai-panel')", "verified AI assistant available");
  const networkStart = browser.requests.length;
  const providerStart = (await fixtureCalls()).length;
  await browser.click('a[href="/extract-text"]');
  await browser.selectFiles([path.join(browser.workDir, "original.pdf")]);
  await browser.click(".process-button:not(.account-submit)");
  await browser.waitForExpression("!!document.querySelector('.ai-load-text')", "local text extraction result");
  await browser.click(".ai-load-text");
  await browser.waitForExpression("document.querySelector('#ai-context').value.includes('Original Page One')", "local text preview");
  await browser.evaluate(`(() => { const area = document.querySelector('#ai-context'); const start = area.value.indexOf('Original Page One'); area.setSelectionRange(start, start + 'Original Page One'.length); })()`);
  await browser.click("#ai-use-selection");
  await browser.waitForExpression("document.querySelector('#ai-context').value === 'Original Page One'", "explicitly selected fragment");
  assert.equal((await fixtureCalls()).length, providerStart, "local operations must not contact AI");
  assert(!browser.requests.slice(networkStart).some(request => request.url.includes("/api/v1/ai/generate")));

  await mode(browser, "summarize");
  await browser.fill("#ai-prompt", "One sentence");
  await browser.click("#ai-consent");
  await browser.fill("#ai-prompt", "Two sentences");
  await confirmSend(browser);
  await browser.waitForExpression("document.querySelector('#ai-output-text')?.value.startsWith('SUMMARY:')", "summary returned");
  await mode(browser, "rephrase");
  await browser.fill("#ai-prompt", "Formal language");
  await confirmSend(browser);
  await browser.waitForExpression("document.querySelector('#ai-output-text')?.value.startsWith('REPHRASE:')", "rephrased text returned");
  await mode(browser, "chat");
  await browser.fill("#ai-prompt", "What is on page one?");
  await confirmSend(browser);
  await browser.waitForExpression("document.querySelector('#ai-conversation')?.textContent.includes('history=0')", "chat reply");
  await browser.waitForExpression("!document.querySelector('#ai-prompt').disabled", "chat request finished");
  await browser.fill("#ai-prompt", "Follow-up question");
  await confirmSend(browser);
  await browser.waitForExpression("document.querySelector('#ai-conversation')?.textContent.includes('history=1')", "follow-up includes local conversation");
  await browser.click("#ai-clear-chat");
  await browser.waitForExpression("!document.querySelector('#ai-conversation') && !document.querySelector('#ai-result')", "local chat erased");
  const calls = (await fixtureCalls()).slice(providerStart);
  assert.equal(calls.length, 4);
  assert(calls.every(call => call.input.document_text === "Original Page One"));
  assert.equal(calls[0].input.request, "Two sentences");
  assert.deepEqual(calls[3].input.prior_turns.map(turn => turn.question), ["What is on page one?"]);
  assert(!await browser.evaluate("[...Object.values(localStorage), ...Object.values(sessionStorage)].some(value => value.includes('Follow-up question'))"), "transcript must remain in memory");
  console.log("Browser AI local text selection, explicit consent, summarize/rephrase, contextual chat and conversation clearing passed");
}

export async function testAiCircuit(browser, session) {
  const client = api(browser.origin, session.access_token);
  const before = (await fixtureCalls()).length;
  const budgetBefore = globalRequests();
  for (let attempt = 0; attempt < 3; attempt++) {
    const result = await status(await client("/generate", generate({ prompt: "fixture:fail" })), 503);
    assert(!JSON.stringify(await result.json()).includes("provider-only error text"));
  }
  await status(await client("/generate", generate({ prompt: "Should not reach provider" })), 503);
  assert.equal((await fixtureCalls()).length, before + 3, "open circuit blocks provider calls and automatic retries");
  assert.equal(globalRequests(), budgetBefore + 3, "only admitted attempts consume shared budget");
  return globalRequests();
}

export function verifyAiAccountDeletion(session, globalBefore) {
  assert.equal(accountRequests(session.user.id), 0);
  assert.equal(globalRequests(), globalBefore, "account deletion must not replenish shared provider budget");
  console.log("AI circuit breaker and account deletion budget invariants passed");
}
