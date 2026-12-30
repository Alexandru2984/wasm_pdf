import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFile, rm, stat } from "node:fs/promises";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const TIMEOUT_MS = 30_000;

export class Chrome {
  static async launch(origin, workDir) {
    const profile = path.join(workDir, "chrome-profile");
    const process = spawn(
      globalThis.process.env.BROWSER_BIN || "google-chrome",
      [
        "--headless=new",
        "--remote-debugging-port=0",
        `--user-data-dir=${profile}`,
        "--disable-gpu",
        "--disable-dev-shm-usage",
        "--disable-background-networking",
        "--disable-extensions",
        "--disable-sync",
        "--no-first-run",
        "--no-default-browser-check",
        "--no-proxy-server",
        "--window-size=1280,900",
        "about:blank",
      ],
      { stdio: "ignore" },
    );
    let spawnError;
    process.on("error", (error) => { spawnError = error; });
    const portFile = path.join(profile, "DevToolsActivePort");
    let socket;
    try {
      const deadline = Date.now() + TIMEOUT_MS;
      let page;
      while (Date.now() < deadline) {
        if (spawnError) throw spawnError;
        if (process.exitCode !== null) throw new Error(`Chrome exited (${process.exitCode})`);
        try {
          const [port] = (await readFile(portFile, "utf8")).split("\n");
          const response = await fetch(`http://127.0.0.1:${port}/json/list`, {
            signal: AbortSignal.timeout(2_000),
          });
          page = (await response.json()).find((target) => target.type === "page");
          if (page) break;
        } catch {
          // DevTools is still starting.
        }
        await delay(100);
      }
      assert(page, "Chrome DevTools did not become ready");
      socket = new WebSocket(page.webSocketDebuggerUrl);
      await new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error("DevTools connection timed out")), TIMEOUT_MS);
        socket.addEventListener("open", () => { clearTimeout(timer); resolve(); }, { once: true });
        socket.addEventListener("error", () => {
          clearTimeout(timer);
          reject(new Error("DevTools connection failed"));
        }, { once: true });
      });
      const browser = new Chrome(process, socket, origin, workDir);
      for (const domain of ["Page", "DOM", "Runtime", "Network", "Log"]) {
        await browser.command(`${domain}.enable`);
      }
      await browser.command("Page.setDownloadBehavior", {
        behavior: "allow",
        downloadPath: workDir,
      });
      return browser;
    } catch (error) {
      socket?.close();
      process.kill();
      throw error;
    }
  }

  constructor(process, socket, origin, workDir) {
    this.process = process;
    this.socket = socket;
    this.origin = origin;
    this.workDir = workDir;
    this.nextId = 0;
    this.pending = new Map();
    this.requests = [];
    this.requestById = new Map();
    this.exceptions = [];
    this.cspViolations = [];

    socket.addEventListener("message", (event) => this.receive(JSON.parse(event.data)));
    socket.addEventListener("close", () => {
      for (const pending of this.pending.values()) {
        clearTimeout(pending.timer);
        pending.reject(new Error("DevTools connection closed"));
      }
      this.pending.clear();
    });
  }

  receive(message) {
    if (message.id !== undefined) {
      const pending = this.pending.get(message.id);
      if (!pending) return;
      this.pending.delete(message.id);
      clearTimeout(pending.timer);
      if (message.error) {
        pending.reject(new Error(`${pending.method}: ${message.error.message}`));
      } else {
        pending.resolve(message.result);
      }
      return;
    }
    const { method, params } = message;
    if (method === "Network.requestWillBeSent") {
      const request = {
        id: params.requestId,
        url: params.request.url,
        method: params.request.method,
        postData: params.request.postData,
        finished: false,
      };
      this.requests.push(request);
      this.requestById.set(request.id, request);
    } else if (method === "Network.responseReceived") {
      const request = this.requestById.get(params.requestId);
      if (request) {
        request.status = params.response.status;
        request.headers = params.response.headers;
      }
    } else if (method === "Network.loadingFinished") {
      const request = this.requestById.get(params.requestId);
      if (request) request.finished = true;
    } else if (method === "Runtime.exceptionThrown") {
      this.exceptions.push(params.exceptionDetails.text);
    } else if (method === "Log.entryAdded" && /content security policy|violates.*directive/i.test(params.entry.text)) {
      this.cspViolations.push(params.entry.text);
    }
  }

  command(method, params = {}) {
    return new Promise((resolve, reject) => {
      const id = ++this.nextId;
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`${method} timed out`));
      }, TIMEOUT_MS);
      this.pending.set(id, { method, resolve, reject, timer });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }

  async evaluate(expression, userGesture = false) {
    const result = await this.command("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: true,
      userGesture,
    });
    if (result.exceptionDetails) {
      throw new Error(`Browser evaluation failed: ${result.exceptionDetails.text}`);
    }
    return result.result.value;
  }

  async waitFor(condition, label, timeout = TIMEOUT_MS) {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      if (await condition()) return;
      await delay(100);
    }
    throw new Error(`Timed out waiting for ${label}`);
  }

  async waitForExpression(expression, label, timeout = TIMEOUT_MS) {
    await this.waitFor(async () => {
      try {
        return await this.evaluate(expression);
      } catch (error) {
        if (!/context.*destroyed|Cannot find context|Inspected target navigated/i.test(error.message)) {
          throw error;
        }
        return false;
      }
    }, label, timeout);
  }

  async navigate(route, selector) {
    await this.command("Page.navigate", { url: this.origin + route });
    await this.waitForExpression(
      `location.pathname === ${JSON.stringify(route)} && !!document.querySelector(${JSON.stringify(selector)})`,
      route,
    );
  }

  async click(selector) {
    const element = `document.querySelector(${JSON.stringify(selector)})`;
    await this.waitForExpression(`${element} && !${element}.disabled`, selector);
    await this.evaluate(`${element}.click()`, true);
  }

  async clickText(text, selector = "button") {
    const element = `[...document.querySelectorAll(${JSON.stringify(selector)})].find(element => element.textContent.trim() === ${JSON.stringify(text)})`;
    await this.waitForExpression(`!!(${element}) && !(${element}).disabled`, text);
    await this.evaluate(`(${element}).click()`, true);
  }

  async fill(selector, value) {
    await this.waitForExpression(`!!document.querySelector(${JSON.stringify(selector)})`, selector);
    await this.evaluate(`(() => {
      const field = document.querySelector(${JSON.stringify(selector)});
      field.value = ${JSON.stringify(value)};
      field.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
  }

  async selectFiles(files) {
    const { root } = await this.command("DOM.getDocument", { depth: 1 });
    const { nodeId } = await this.command("DOM.querySelector", {
      nodeId: root.nodeId,
      selector: "#pdf-files",
    });
    assert(nodeId, "PDF input missing");
    await this.command("DOM.setFileInputFiles", { files, nodeId });
    await this.waitForExpression(
      `document.querySelectorAll(".queue-item").length === ${files.length}`,
      "file queue",
    );
  }

  async download(name) {
    const selector = `a[download="${name}"]`;
    const destination = path.join(this.workDir, name);
    await rm(destination, { force: true });
    await this.click(selector);
    await this.waitFor(async () => {
      try { return (await stat(destination)).size > 0; } catch { return false; }
    }, `download ${name}`);
    return destination;
  }

  async completedRequest(route, from, method = "POST") {
    const find = () => this.requests.slice(from).find(
      (request) => request.url === this.origin + route &&
        request.method === method && request.finished,
    );
    await this.waitFor(() => find(), `${method} ${route}`);
    return find();
  }

  async jsonResponse(request) {
    const result = await this.command("Network.getResponseBody", { requestId: request.id });
    const body = result.base64Encoded ? Buffer.from(result.body, "base64").toString("utf8") : result.body;
    return JSON.parse(body);
  }

  async sessionCookie() {
    const { cookies } = await this.command("Network.getCookies", {
      urls: [this.origin + "/api/v1/auth/refresh"],
    });
    return cookies.find((cookie) => cookie.name === "pdf_editor_session");
  }

  async close() {
    this.socket.close();
    if (this.process.exitCode !== null) return;
    this.process.kill("SIGTERM");
    await new Promise((resolve) => {
      const timer = setTimeout(() => {
        this.process.kill("SIGKILL");
        resolve();
      }, 3_000);
      this.process.once("exit", () => { clearTimeout(timer); resolve(); });
    });
  }
}
