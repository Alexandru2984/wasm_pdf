import assert from "node:assert/strict";
import { randomBytes, randomUUID } from "node:crypto";
import { mkdir } from "node:fs/promises";
import path from "node:path";
import { Chrome } from "./chrome.mjs";
import { testStorageApi, testStorageUi, saveStorageFixture, verifyStorageAccountDeletion, sql } from "./storage.mjs";
import { testWebhookUnverified, testWebhookApi, startWebhookUi, finishWebhookUi, verifyWebhookAccountDeletion } from "./webhooks.mjs";
import { testRagUnverified, testRagApi, testRagUi, verifyRagAccountDeletion } from "./rag.mjs";
import { testAiUnverified, testAiApi, testAiUi, testAiCircuit, verifyAiAccountDeletion } from "./ai.mjs";

const AUTH = "/api/v1/auth";
const accountTitle = (name) =>
  `document.querySelector("#account-title")?.textContent === ${JSON.stringify(name)}`;

function newAccount(name) {
  return {
    email: `${randomUUID()}@example.test`,
    display_name: name,
    password: randomBytes(24).toString("hex"),
  };
}

function cookieHeader(cookie) {
  assert(cookie, "authenticated browser session cookie missing");
  return `${cookie.name}=${cookie.value}`;
}

function responseCookie(response) {
  const value = response.headers.get("set-cookie");
  assert(value, "session response must set a cookie");
  return value.split(";")[0];
}

function assertStatus(response, expected, code) {
  assert.equal(response.status, expected, code ?? "authentication response status");
  if (code) assert.equal(response.body?.error?.code, code);
  return response.body;
}

// Direct API requests are independent of Chrome's cookie jar. This lets the
// suite exercise stale sessions, a second tenant, and concurrent replay.
function createApi(origin) {
  return async (route, { method = "GET", token, cookie, csrf, body } = {}) => {
    const headers = {};
    if (token) headers.authorization = `Bearer ${token}`;
    if (cookie) headers.cookie = cookie;
    if (csrf) headers["x-csrf-token"] = csrf;
    if (body !== undefined) headers["content-type"] = "application/json";
    const response = await fetch(origin + AUTH + route, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      redirect: "error",
      signal: AbortSignal.timeout(20_000),
    });
    const text = await response.text();
    return {
      status: response.status,
      headers: response.headers,
      body: text ? JSON.parse(text) : null,
    };
  };
}

function assertAuthResponse(body, account) {
  assert(body?.access_token && body?.csrf_token, "authentication tokens missing");
  assert.equal(body.user.email, account.email);
  return body;
}

async function browserAuthResponse(browser, start, route, status, account) {
  const request = await browser.completedRequest(AUTH + route, start);
  assert.equal(request.status, status);
  const cacheControl = Object.entries(request.headers).find(([name]) => name.toLowerCase() === "cache-control");
  assert(cacheControl?.[1].includes("no-store"), "auth response must be non-cacheable");
  return assertAuthResponse(await browser.jsonResponse(request), account);
}

async function assertBrowserCookie(browser, session) {
  const cookie = await browser.sessionCookie();
  assert(cookie?.httpOnly && cookie.secure && cookie.sameSite === "Strict", "session cookie security flags");
  assert.equal(cookie.path, AUTH);
  await browser.waitForExpression(
    `sessionStorage.getItem("pdf_editor_csrf") === ${JSON.stringify(session.csrf_token)}`,
    "stored CSRF token",
  );
  assert(await browser.evaluate(
    `![...Object.values(localStorage), ...Object.values(sessionStorage)].includes(${JSON.stringify(session.access_token)})`,
  ), "access token must stay out of web storage");
  return cookieHeader(cookie);
}

async function fillCredentials(browser, account) {
  await browser.fill("#auth-email", account.email);
  await browser.fill("#auth-password", account.password);
}

async function unauthenticatedRoutes(api) {
  const id = randomUUID();
  const routes = [
    ["/me", "GET"],
    ["/profile", "PUT", { display_name: "Another user" }],
    ["/password", "PUT", { current_password: "invalid", new_password: "invalid" }],
    ["/account", "DELETE", { password: "invalid" }],
    ["/sessions", "GET"],
    [`/sessions/${id}`, "DELETE"],
    ["/sessions/others/revoke", "POST"],
    ["/passkeys", "GET"],
    ["/passkeys/register/start", "POST", { nickname: "invalid", password: "invalid" }],
    [`/passkeys/${id}`, "DELETE", { password: "invalid" }],
    ["/mfa/backup-codes/regenerate", "POST", { password: "invalid" }],
    ["/mfa/disable", "POST", { password: "invalid" }],
    ["/email/verification/request", "POST"],
    ["/refresh", "POST"],
    ["/logout", "POST"],
  ];
  for (const [route, method, body] of routes) {
    assertStatus(await api(route, { method, body }), 401, "unauthorized");
  }
  assertStatus(await api("/me", { token: "invalid.token.signature" }), 401, "unauthorized");
  console.log("Unauthenticated and invalid-token authorization checks passed");
}

async function registerBrowser(browser, account) {
  await browser.navigate("/", "#auth-email");
  await browser.clickText("Cont nou");
  await browser.fill("#display-name", account.display_name);
  await fillCredentials(browser, account);
  const start = browser.requests.length;
  await browser.click(".account-submit");
  await browser.waitForExpression(accountTitle(account.display_name), "registered browser account");
  return browserAuthResponse(browser, start, "/register", 201, account);
}

async function enrollBrowserPasskey(browser, account) {
  await browser.clickText("Securitate cont");
  await browser.waitForExpression("!!document.querySelector('#passkey-nickname')", "account security");
  await browser.fill("#passkey-nickname", "Chrome virtual passkey");
  await browser.fill("#security-password", account.password);
  const start = browser.requests.length;
  await browser.clickText("Adaugă passkey");
  await browser.waitForExpression("!!document.querySelector('.security-grid .notice')", "passkey enrollment result");
  const message = await browser.evaluate("document.querySelector('.security-grid .notice').textContent");
  assert.equal(message, "Passkey înregistrat.", "WebAuthn enrollment");
  const finish = await browser.completedRequest(AUTH + "/passkeys/register/finish", start);
  assert.equal(finish.status, 200);
  const registered = await browser.jsonResponse(finish);
  const codes = await browser.evaluate("[...document.querySelectorAll('.backup-codes code')].map(code => code.textContent)");
  assert.equal(codes.length, 10);
  assert(codes.every((code, index) => code === registered.backup_codes[index]), "displayed recovery codes");
  return { registered, codes, finishBody: JSON.parse(finish.postData) };
}

async function loginBrowser(browser, account) {
  if (await browser.evaluate("document.querySelector('#account-title')?.textContent === 'Creează cont'")) {
    await browser.clickText("Am deja cont");
  }
  await fillCredentials(browser, account);
  const start = browser.requests.length;
  await browser.click(".account-submit");
  await browser.waitForExpression(
    `(${accountTitle(account.display_name)}) || !!document.querySelector(".account-panel .notice.error")`,
    "WebAuthn sign-in",
  );
  assert.equal(await browser.evaluate("document.querySelector('#account-title').textContent"),
    account.display_name, "WebAuthn sign-in result");
  const challenge = await browser.completedRequest(AUTH + "/login", start);
  assert.equal(challenge.status, 202, "MFA password step");
  const finish = await browser.completedRequest(AUTH + "/passkeys/login/finish", start);
  const session = await browserAuthResponse(browser, start, "/passkeys/login/finish", 200, account);
  return { session, finishBody: JSON.parse(finish.postData) };
}

async function startMfa(api, account) {
  const response = await api("/login", {
    method: "POST",
    body: { email: account.email, password: account.password },
  });
  assert.equal(response.status, 202, "MFA required after password");
  assert.equal(response.headers.get("set-cookie"), null, "password step cannot issue a session");
  assert.equal(response.body.status, "mfa_required");
  assert(response.body.ceremony_id && response.body.public_key, "MFA challenge missing");
  return response.body;
}

async function addAuthenticator(browser) {
  await browser.command("WebAuthn.enable", { enableUI: false });
  const { authenticatorId } = await browser.command("WebAuthn.addVirtualAuthenticator", {
    options: {
      protocol: "ctap2",
      transport: "internal",
      hasResidentKey: true,
      hasUserVerification: true,
      isUserVerified: true,
      automaticPresenceSimulation: true,
    },
  });
  return authenticatorId;
}

async function registerOnSecondDevice(browser, challenge) {
  // Register with a distinct authenticator: the relying party excludes the
  // credential already present on the first device.
  const secondDir = path.join(browser.workDir, "second-device");
  await mkdir(secondDir);
  const second = await Chrome.launch(browser.origin, secondDir);
  try {
    await second.navigate("/", "#auth-email");
    await addAuthenticator(second);
    const credential = await second.evaluate(
      `window.pdfEditorWebAuthn.createCredential(${JSON.stringify(challenge.public_key)})`,
      true,
    );
    assert.equal(second.exceptions.length, 0, "second-device browser exceptions");
    assert.equal(second.cspViolations.length, 0, "second-device CSP violations");
    return credential;
  } finally {
    await second.close();
  }
}

export async function testAuth(browser) {
  const api = createApi(browser.origin);
  await unauthenticatedRoutes(api);
  const alice = newAccount("Browser Alice");
  const bob = newAccount("Browser Bob");

  const initial = await registerBrowser(browser, alice);
  const initialCookie = await assertBrowserCookie(browser, initial);
  const authenticatorId = await addAuthenticator(browser);
  const aliceToken = initial.access_token;
  const bobRegistration = await api("/register", { method: "POST", body: bob });
  const bobSession = assertAuthResponse(assertStatus(bobRegistration, 201), bob);
  const bobCookie = responseCookie(bobRegistration);
  const bobToken = bobSession.access_token;
  const otherAlice = assertAuthResponse(assertStatus(await api("/login", {
    method: "POST", body: { email: alice.email, password: alice.password },
  }), 200), alice);

  const aliceSessions = assertStatus(await api("/sessions", { token: aliceToken }), 200).sessions;
  const bobSessions = assertStatus(await api("/sessions", { token: bobToken }), 200).sessions;
  assert.equal(aliceSessions.length, 2);
  assert.equal(bobSessions.length, 1);
  const aliceSessionId = aliceSessions.find((session) => session.current).id;
  const otherAliceSessionId = aliceSessions.find((session) => !session.current).id;
  const bobSessionId = bobSessions[0].id;
  assertStatus(await api(`/sessions/${bobSessionId}`, { method: "DELETE", token: aliceToken }), 404, "not_found");
  assertStatus(await api(`/sessions/${aliceSessionId}`, { method: "DELETE", token: bobToken }), 404, "not_found");
  assertStatus(await api(`/sessions/${aliceSessionId}`, { method: "DELETE", token: aliceToken }), 400, "invalid_request");

  for (const route of ["/refresh", "/logout"]) {
    assertStatus(await api(route, { method: "POST", cookie: initialCookie }), 403, "invalid_csrf");
    assertStatus(await api(route, { method: "POST", cookie: initialCookie, csrf: "invalid" }), 403, "invalid_csrf");
  }
  assertStatus(await api("/me", { cookie: initialCookie }), 401, "unauthorized");
  assertStatus(await api("/me", { token: aliceToken }), 200);
  assertStatus(await api("/register", { method: "POST", body: alice }), 409, "email_taken");
  assertStatus(await api("/login", { method: "POST", body: { email: bob.email, password: "incorrect" } }), 401, "invalid_credentials");
  console.log("Account isolation, cookie flags and CSRF checks passed");
  await testWebhookUnverified(browser, initial);
  await testAiUnverified(browser, initial);
  await testRagUnverified(browser, initial);
  await testStorageApi(browser, initial, bobSession);
  const bobWebhook = await testWebhookApi(browser, initial, bobSession);
  await testAiApi(browser, initial, bobSession);
  // Start a fresh per-minute rate-limit window for the separate RAG suite. Daily budgets remain intact.
  sql("DELETE FROM rate_limit_buckets WHERE category = 'ai_generate'");
  const bobRag = await testRagApi(browser, initial, bobSession);

  const enrollment = await enrollBrowserPasskey(browser, alice);
  const credentialId = enrollment.registered.credential_id;
  const virtual = await browser.command("WebAuthn.getCredentials", { authenticatorId });
  assert.equal(virtual.credentials.length, 1);
  assert.equal(virtual.credentials[0].rpId, "localhost");
  assertStatus(await api("/passkeys/register/finish", {
    method: "POST", token: aliceToken, body: enrollment.finishBody,
  }), 401, "invalid_mfa");
  assertStatus(await api(`/passkeys/${credentialId}`, {
    method: "DELETE", token: bobToken, body: { password: bob.password },
  }), 404, "not_found");
  assertStatus(await api(`/passkeys/${credentialId}`, {
    method: "DELETE", token: aliceToken, body: { password: "wrong" },
  }), 401, "invalid_credentials");

  // A real, unconsumed signed registration challenge is bound both to the
  // account and to the session that requested it.
  const secondChallenge = assertStatus(await api("/passkeys/register/start", {
    method: "POST", token: aliceToken, body: { nickname: "Second key", password: alice.password },
  }), 200);
  const secondCredential = await registerOnSecondDevice(browser, secondChallenge);
  const registration = { ceremony_id: secondChallenge.ceremony_id, credential: secondCredential };
  assertStatus(await api("/passkeys/register/finish", {
    method: "POST", token: bobToken, body: registration,
  }), 401, "invalid_mfa");
  assertStatus(await api("/passkeys/register/finish", {
    method: "POST", token: otherAlice.access_token, body: registration,
  }), 401, "invalid_mfa");
  const second = assertStatus(await api("/passkeys/register/finish", {
    method: "POST", token: aliceToken, body: registration,
  }), 200);
  assert.equal(second.backup_codes.length, 0, "additional keys must not disclose backup codes");
  assertStatus(await api(`/passkeys/${second.credential_id}`, {
    method: "DELETE", token: aliceToken, body: { password: alice.password },
  }), 204);
  const keys = assertStatus(await api("/passkeys", { token: aliceToken }), 200);
  assert.equal(keys.passkeys.length, 1);
  assert.equal(keys.unused_backup_codes, 10);
  assert(!("backup_codes" in keys), "backup codes cannot be read again");
  console.log("Native WebAuthn enrollment, registration identity/session binding and replay passed");

  await browser.clickText("Logout", ".account-actions button");
  await browser.waitForExpression("!!document.querySelector('#auth-email')", "logged out browser");
  assert(!await browser.sessionCookie(), "logout clears the session cookie");
  assertStatus(await api("/me", { token: aliceToken }), 401, "unauthorized");
  assertStatus(await api("/refresh", {
    method: "POST", cookie: initialCookie, csrf: initial.csrf_token,
  }), 401, "unauthorized");

  const loggedIn = await loginBrowser(browser, alice);
  let current = loggedIn.session;
  const loginCookie = await assertBrowserCookie(browser, current);
  assertStatus(await api("/passkeys/login/finish", {
    method: "POST", body: loggedIn.finishBody,
  }), 401, "invalid_mfa");
  const signed = await browser.command("WebAuthn.getCredentials", { authenticatorId });
  assert(signed.credentials.some((credential) => credential.signCount > 0), "virtual authenticator signed challenge");

  // Generate a genuine assertion, then alter the origin in clientDataJSON.
  // The rejected ceremony cannot subsequently be redeemed with its original assertion.
  const badOriginChallenge = await startMfa(api, alice);
  const originalAssertion = await browser.evaluate(
    `window.pdfEditorWebAuthn.getCredential(${JSON.stringify(badOriginChallenge.public_key)})`,
    true,
  );
  const altered = structuredClone(originalAssertion);
  const clientData = JSON.parse(Buffer.from(altered.response.clientDataJSON, "base64url").toString("utf8"));
  clientData.origin = "https://invalid.example.test";
  altered.response.clientDataJSON = Buffer.from(JSON.stringify(clientData)).toString("base64url");
  for (const credential of [altered, originalAssertion]) {
    assertStatus(await api("/passkeys/login/finish", {
      method: "POST", body: { ceremony_id: badOriginChallenge.ceremony_id, credential },
    }), 401, "invalid_mfa");
  }
  console.log("Native WebAuthn sign-in, origin rejection and authentication replay passed");

  // Race the same recovery code against two independent, valid ceremonies.
  const challenges = [await startMfa(api, alice), await startMfa(api, alice)];
  const redeemed = await Promise.all(challenges.map((challenge) => api("/mfa/backup-code", {
    method: "POST",
    body: { ceremony_id: challenge.ceremony_id, code: enrollment.codes[0] },
  })));
  assert.deepEqual(redeemed.map((response) => response.status).sort(), [200, 401]);
  const backupSession = assertAuthResponse(redeemed.find((response) => response.status === 200).body, alice);
  assert.equal(redeemed.find((response) => response.status === 401).body.error.code, "invalid_mfa");
  assert.equal(assertStatus(await api("/passkeys", { token: backupSession.access_token }), 200).unused_backup_codes, 9);
  console.log("Transactional one-time backup codes passed");

  // A real reload rotates the cookie and invalidates the previous access token.
  const refreshStart = browser.requests.length;
  await browser.command("Page.reload");
  await browser.waitForExpression(accountTitle(alice.display_name), "restored browser session");
  const refreshed = await browserAuthResponse(browser, refreshStart, "/refresh", 200, alice);
  const freshCookie = await assertBrowserCookie(browser, refreshed);
  assert(freshCookie !== loginCookie, "refresh rotates the session cookie");
  assertStatus(await api("/me", { token: current.access_token }), 401, "unauthorized");
  assertStatus(await api("/refresh", { method: "POST", cookie: loginCookie, csrf: current.csrf_token }), 401, "unauthorized");
  current = refreshed;
  await startWebhookUi(browser);
  await testStorageUi(browser);
  await finishWebhookUi(browser);
  sql("DELETE FROM rate_limit_buckets WHERE category = 'ai_generate'");
  await testAiUi(browser);
  await testRagUi(browser);
  assertStatus(await api(`/sessions/${otherAliceSessionId}`, {
    method: "DELETE", token: current.access_token,
  }), 204);
  assertStatus(await api("/me", { token: otherAlice.access_token }), 401, "unauthorized");

  // The same old cookie cannot be refreshed by two concurrent requests.
  const rotated = await Promise.all([0, 1].map(() => api("/refresh", {
    method: "POST", cookie: bobCookie, csrf: bobSession.csrf_token,
  })));
  assert.deepEqual(rotated.map((response) => response.status).sort(), [200, 401]);
  const newBob = assertAuthResponse(rotated.find((response) => response.status === 200).body, bob);
  assertStatus(await api("/me", { token: bobToken }), 401, "unauthorized");
  assertStatus(await api("/me", { token: newBob.access_token }), 200);
  console.log("Session reload, revocation and concurrent refresh replay passed");

  const newPassword = randomBytes(24).toString("hex");
  assertStatus(await api("/password", {
    method: "PUT", token: current.access_token, body: { current_password: "wrong", new_password: newPassword },
  }), 401, "invalid_credentials");
  const changed = assertAuthResponse(assertStatus(await api("/password", {
    method: "PUT", token: current.access_token, body: { current_password: alice.password, new_password: newPassword },
  }), 200), alice);
  for (const token of [current.access_token, backupSession.access_token]) {
    assertStatus(await api("/me", { token }), 401, "unauthorized");
  }
  assertStatus(await api("/login", { method: "POST", body: { email: alice.email, password: alice.password } }), 401, "invalid_credentials");
  assertStatus(await api("/mfa/disable", {
    method: "POST", token: changed.access_token, body: { password: "wrong" },
  }), 401, "invalid_credentials");
  assertStatus(await api("/mfa/disable", {
    method: "POST", token: changed.access_token, body: { password: newPassword },
  }), 204);
  const disabled = assertStatus(await api("/passkeys", { token: changed.access_token }), 200);
  assert.equal(disabled.passkeys.length, 0);
  assert.equal(disabled.unused_backup_codes, 0);
  assertAuthResponse(assertStatus(await api("/login", {
    method: "POST", body: { email: alice.email, password: newPassword },
  }), 200), alice);

  assertStatus(await api("/account", {
    method: "DELETE", token: newBob.access_token, body: { password: "wrong" },
  }), 401, "invalid_credentials");
  sql("DELETE FROM rate_limit_buckets WHERE category = 'ai_generate'");
  const aiGlobalBefore = await testAiCircuit(browser, newBob);
  const bobFile = await saveStorageFixture(browser, newBob);
  assertStatus(await api("/account", {
    method: "DELETE", token: newBob.access_token, body: { password: bob.password },
  }), 204);
  assertStatus(await api("/me", { token: newBob.access_token }), 401, "unauthorized");
  assertStatus(await api("/me", { token: changed.access_token }), 200);
  console.log("Password change, MFA removal and tenant-scoped account deletion passed");

  const unknown = newAccount("Unknown");
  let limited;
  for (let attempt = 0; attempt < 21; attempt++) {
    const response = await api("/login", {
      method: "POST", body: { email: unknown.email, password: unknown.password },
    });
    if (response.status === 429) {
      limited = response;
      break;
    }
    assertStatus(response, 401, "invalid_credentials");
  }
  assert(limited, "login rate limit must reject repeated requests");
  assertStatus(limited, 429, "rate_limited");
  assert(Number(limited.headers.get("retry-after")) > 0, "positive Retry-After");
  console.log("Distributed account rate limit passed");
  await verifyStorageAccountDeletion(bobFile);
  await verifyWebhookAccountDeletion(bobWebhook, bobFile);
  verifyAiAccountDeletion(newBob, aiGlobalBefore);
  verifyRagAccountDeletion(bobRag);
  await browser.command("WebAuthn.disable");
}
