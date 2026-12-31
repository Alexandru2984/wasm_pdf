import { createServer } from "node:http";
import { createHmac, timingSafeEqual } from "node:crypto";
import { writeFile } from "node:fs/promises";

// Isolated test receiver. The signing secrets are synthetic and kept in memory.
const [host, portFile] = process.argv.slice(2);
const controlToken = process.env.E2E_WEBHOOK_CONTROL_TOKEN;
if (!host || !portFile || !controlToken) throw new Error("receiver configuration missing");
const endpoints = new Map();
let trapHits = 0;

function reply(res, status, value) {
  res.writeHead(status, value === undefined ? {} : { "content-type": "application/json" });
  res.end(value === undefined ? undefined : JSON.stringify(value));
}

async function body(req) {
  const chunks = [];
  let length = 0;
  for await (const chunk of req) {
    length += chunk.length;
    if (length > 8192) throw new Error("body too large");
    chunks.push(chunk);
  }
  return Buffer.concat(chunks).toString("utf8");
}

function authenticate(endpoint, headers, raw) {
  const id = headers["webhook-id"];
  const timestamp = headers["webhook-timestamp"];
  const signature = headers["webhook-signature"];
  if (typeof id !== "string" || !/^[0-9a-f-]{36}$/.test(id) || headers["idempotency-key"] !== id ||
      typeof timestamp !== "string" || !/^\d+$/.test(timestamp) || Math.abs(Date.now() / 1000 - Number(timestamp)) > 300 ||
      typeof signature !== "string" || !/^v1=[0-9a-f]{64}$/.test(signature)) return null;
  const expected = createHmac("sha256", endpoint.key).update(`${timestamp}.${id}.`).update(raw).digest();
  if (!timingSafeEqual(expected, Buffer.from(signature.slice(3), "hex"))) return null;
  const event = JSON.parse(raw);
  if (event.id !== id || event.version !== 1) return null;
  return event;
}

const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, "http://receiver.test");
    if (url.pathname.startsWith("/control/")) {
      if (req.headers.authorization !== `Bearer ${controlToken}`) return reply(res, 401);
      if (url.pathname === "/control/config" && req.method === "POST") {
        const config = JSON.parse(await body(req));
        if (!/^\/hooks\/[a-z-]+$/.test(config.path) || !["success", "first-retry", "always-retry", "redirect"].includes(config.mode)) return reply(res, 400);
        const existing = endpoints.get(config.path);
        if (existing && !config.secret) existing.mode = config.mode;
        else {
          const key = Buffer.from(config.secret, "base64url");
          if (key.length !== 32) return reply(res, 400);
          endpoints.set(config.path, { key, mode: config.mode, attempts: [], seen: new Set(), effects: [], rejected: 0 });
        }
        return reply(res, 204);
      }
      if (url.pathname === "/control/state") {
        const endpoint = endpoints.get(url.searchParams.get("path"));
        if (!endpoint) return reply(res, 404);
        return reply(res, 200, { attempts: endpoint.attempts, effects: endpoint.effects, rejected: endpoint.rejected, trapHits });
      }
      return reply(res, 404);
    }
    if (url.pathname === "/trap") {
      trapHits++;
      return reply(res, 204);
    }
    const endpoint = endpoints.get(url.pathname);
    if (!endpoint || req.method !== "POST") return reply(res, 404);
    const raw = await body(req);
    const event = authenticate(endpoint, req.headers, raw);
    if (!event) {
      endpoint.rejected++;
      return reply(res, 401);
    }
    const attempt = { id: event.id, timestamp: req.headers["webhook-timestamp"], signature: req.headers["webhook-signature"], raw };
    const first = !endpoint.attempts.some(previous => previous.id === event.id);
    endpoint.attempts.push(attempt);
    if (endpoint.mode === "redirect") {
      res.writeHead(307, { location: "/trap" });
      return res.end();
    }
    if (endpoint.mode === "always-retry") return reply(res, 503);
    // Deduplication happens before applying the effect, even if the first ACK is lost.
    if (!endpoint.seen.has(event.id)) {
      endpoint.seen.add(event.id);
      endpoint.effects.push(event);
    }
    if (endpoint.mode === "first-retry" && first) return reply(res, 503);
    return reply(res, 204);
  } catch {
    reply(res, 400);
  }
});
server.listen(0, host, async () => {
  await writeFile(portFile, String(server.address().port), { mode: 0o600 });
});
