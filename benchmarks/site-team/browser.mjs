#!/usr/bin/env node
/*
 * Site-team browser acceptance harness.
 *
 *   ./check /absolute/path/to/site
 *
 * Serves the site from a loopback-only static server, drives the system
 * Chromium in headless mode over the DevTools protocol, captures mobile and
 * desktop screenshots next to (never inside) the site directory, and prints a
 * JSON result on stdout. Exit status: 0 accepted, 1 functional failure,
 * 2 harness/usage failure.
 *
 * No npm modules are used. Node 24 built-in fetch/WebSocket provide the CDP
 * transport; Chromium gets a disposable profile under TMPDIR.
 *
 * Optional functional assertions live in ./assertions.mjs beside this file.
 * When present, its default export (or `run` export) is called once per
 * viewport with the API described at the end of this file.
 */

import { spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import * as fs from "node:fs";
import { promises as fsp } from "node:fs";
import { createServer } from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const TOOL = "site-team-browser-harness";
const TOOL_VERSION = 1;
const HARNESS_DIR = path.dirname(fileURLToPath(import.meta.url));
const ASSERTIONS_FILE = path.join(HARNESS_DIR, "assertions.mjs");

const VIEWPORTS = [
  { name: "mobile", width: 390, height: 844, mobile: true },
  { name: "desktop", width: 1366, height: 900, mobile: false },
];

const WEIGHTS = {
  navigation: 10,
  http_root: 10,
  content_present: 12,
  no_uncaught_exceptions: 10,
  no_horizontal_overflow: 12,
  above_fold_content: 8,
  interactive_elements: 4,
  asset_integrity: 8,
  no_external_requests: 10,
  console_clean: 6,
  title_present: 2,
  screenshot_dimensions: 2,
  viewport_meta: 4,
  mobile_layout_width: 4,
  tap_targets: 6,
};

const ASSERTION_MAX_WEIGHT = 8;
const ASSERTION_TOTAL_WEIGHT = 40;
const ASSERTION_TIMEOUT_MS = 20000;
const NAVIGATION_TIMEOUT_MS = 20000;
const EVALUATE_TIMEOUT_MS = 15000;

const MIME = new Map(Object.entries({
  ".html": "text/html; charset=utf-8",
  ".htm": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".webmanifest": "application/manifest+json; charset=utf-8",
  ".map": "application/json; charset=utf-8",
  ".txt": "text/plain; charset=utf-8",
  ".xml": "application/xml; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".gif": "image/gif",
  ".webp": "image/webp",
  ".avif": "image/avif",
  ".ico": "image/x-icon",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
  ".otf": "font/otf",
  ".mp4": "video/mp4",
  ".webm": "video/webm",
  ".mp3": "audio/mpeg",
  ".wav": "audio/wav",
  ".pdf": "application/pdf",
  ".wasm": "application/wasm",
}));

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function truncate(value, limit) {
  const text = typeof value === "string" ? value : String(value ?? "");
  return text.length > limit ? text.slice(0, limit - 1) + "…" : text;
}

function oneLine(value, limit = 300) {
  return truncate(String(value ?? "").replace(/\s+/g, " ").trim(), limit);
}

function errorMessage(error) {
  if (error instanceof Error) return oneLine(error.message || error.name, 2000);
  return oneLine(error, 2000);
}

function withTimeout(promise, ms, label) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${label} (${ms} ms)`)), ms);
    Promise.resolve(promise).then(
      (value) => { clearTimeout(timer); resolve(value); },
      (error) => { clearTimeout(timer); reject(error); },
    );
  });
}

function findChromium() {
  if (process.env.CHROMIUM_BIN) {
    try {
      fs.accessSync(process.env.CHROMIUM_BIN, fs.constants.X_OK);
      return process.env.CHROMIUM_BIN;
    } catch {
      throw new Error(`CHROMIUM_BIN is not executable: ${process.env.CHROMIUM_BIN}`);
    }
  }
  const absolute = [
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/usr/local/bin/chromium",
    "/usr/local/bin/google-chrome",
  ];
  for (const candidate of absolute) {
    try {
      fs.accessSync(candidate, fs.constants.X_OK);
      return candidate;
    } catch {
      // keep looking
    }
  }
  for (const name of ["chromium", "chromium-browser", "google-chrome-stable", "google-chrome"]) {
    for (const dir of (process.env.PATH || "").split(path.delimiter)) {
      if (!dir) continue;
      const candidate = path.join(dir, name);
      try {
        fs.accessSync(candidate, fs.constants.X_OK);
        return candidate;
      } catch {
        // keep looking
      }
    }
  }
  throw new Error("system Chromium not found (set CHROMIUM_BIN or install chromium)");
}

function tempProfileDir() {
  const preferred = "/tmp/opencode";
  let base = os.tmpdir();
  try {
    if (fs.statSync(preferred).isDirectory() && fs.accessSync(preferred, fs.constants.W_OK) === undefined) {
      base = preferred;
    }
  } catch {
    base = os.tmpdir();
  }
  return fs.mkdtempSync(path.join(base, "site-team-browser-"));
}

async function launchChromium(profileDir) {
  const binary = findChromium();
  const args = [
    "--headless=new",
    "--remote-debugging-port=0",
    `--user-data-dir=${profileDir}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--disable-domain-reliability",
    "--disable-client-side-phishing-detection",
    "--disable-breakpad",
    "--no-pings",
    "--disable-extensions",
    "--disable-default-apps",
    "--disable-dev-shm-usage",
    "--mute-audio",
    "--metrics-recording-only",
    "--disable-background-timer-throttling",
    "--disable-backgrounding-occluded-windows",
    "--disable-renderer-backgrounding",
    "--disable-features=Translate,MediaRouter,OptimizationHints,InterestFeedContentSuggestions,AutofillServerCommunication,NetworkTimeServiceQuerying,SegmentationPlatform,PrivacySandboxSettings4",
    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
    // Even an IP literal or WebSocket has to pass the proxy; loopback bypasses
    // it so the local static origin still loads.
    "--proxy-server=http://127.0.0.1:9",
    "--proxy-bypass-list=127.0.0.1",
    "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    "--disable-quic",
  ];

  const proc = spawn(binary, args, { stdio: ["ignore", "ignore", "pipe"] });
  let stderr = "";
  proc.stderr.setEncoding("utf8");
  proc.stderr.on("data", (chunk) => {
    stderr = (stderr + chunk).slice(-40000);
  });

  const wsUrl = await new Promise((resolve, reject) => {
    let settled = false;
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      try { proc.kill("SIGKILL"); } catch { /* already gone */ }
      reject(new Error(`Chromium did not expose DevTools within 20 s\n${truncate(stderr, 3000)}`));
    }, 20000);

    const finish = (fn, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      fn(value);
    };

    proc.stderr.on("data", () => {
      const match = stderr.match(/DevTools listening on (ws:\/\/[^\s]+)/);
      if (match) finish(resolve, match[1]);
    });
    proc.once("error", (error) => finish(reject, error));
    proc.once("exit", (code, signal) => {
      finish(reject, new Error(`Chromium exited before DevTools was ready (code ${code}, signal ${signal})\n${truncate(stderr, 3000)}`));
    });
  });

  // Confirm the local DevTools endpoint over its HTTP API and prefer the
  // browser WebSocket URL it reports.
  let browserWsUrl = wsUrl;
  const portMatch = wsUrl.match(/^ws:\/\/127\.0\.0\.1:(\d+)\//);
  if (portMatch) {
    try {
      const response = await fetch(`http://127.0.0.1:${portMatch[1]}/json/version`, {
        signal: AbortSignal.timeout(5000),
      });
      if (response.ok) {
        const info = await response.json();
        if (typeof info.webSocketDebuggerUrl === "string") browserWsUrl = info.webSocketDebuggerUrl;
      }
    } catch {
      // The stderr URL is already authoritative.
    }
  }

  return {
    binary,
    process: proc,
    wsUrl: browserWsUrl,
    stderr: () => stderr,
  };
}

function waitForProcessExit(proc, timeoutMs) {
  return new Promise((resolve) => {
    if (proc.exitCode !== null || proc.signalCode !== null) {
      resolve();
      return;
    }
    const timer = setTimeout(() => {
      try { proc.kill("SIGKILL"); } catch { /* already gone */ }
      resolve();
    }, timeoutMs);
    proc.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
  });
}

async function startStaticServer(root) {
  const realRoot = await fsp.realpath(root);
  const requests = [];

  const send = (req, res, status, headers, body) => {
    const buffer = Buffer.isBuffer(body) ? body : Buffer.from(body ?? "");
    res.writeHead(status, {
      "Cache-Control": "no-store",
      "X-Content-Type-Options": "nosniff",
      ...headers,
    });
    if (req.method === "HEAD") res.end();
    else res.end(buffer);
    requests.push({
      method: req.method,
      url: req.url,
      status,
      bytes: buffer.length,
    });
    if (requests.length > 500) requests.shift();
  };

  const notFound = (req, res) => send(req, res, 404, { "Content-Type": "text/plain; charset=utf-8" }, "Not found\n");

  const server = createServer(async (req, res) => {
    try {
      if (req.method !== "GET" && req.method !== "HEAD") {
        send(req, res, 405, { Allow: "GET, HEAD", "Content-Type": "text/plain; charset=utf-8" }, "Method not allowed\n");
        return;
      }

      let pathname;
      let search;
      try {
        const parsed = new URL(req.url || "/", "http://127.0.0.1");
        pathname = parsed.pathname;
        search = parsed.search;
      } catch {
        send(req, res, 400, { "Content-Type": "text/plain; charset=utf-8" }, "Bad request\n");
        return;
      }

      let decoded;
      try {
        decoded = decodeURIComponent(pathname);
      } catch {
        send(req, res, 400, { "Content-Type": "text/plain; charset=utf-8" }, "Bad request\n");
        return;
      }
      if (decoded.includes("\0")) {
        send(req, res, 400, { "Content-Type": "text/plain; charset=utf-8" }, "Bad request\n");
        return;
      }

      const segments = decoded.split("/").filter(Boolean);
      if (segments.some((segment) => segment.startsWith("."))) {
        notFound(req, res);
        return;
      }

      let target = path.resolve(realRoot, "." + (decoded.startsWith("/") ? decoded : "/" + decoded));
      const inside = (candidate) => candidate === realRoot || candidate.startsWith(realRoot + path.sep);
      if (!inside(target)) {
        notFound(req, res);
        return;
      }

      let stat;
      try {
        stat = await fsp.stat(target);
      } catch {
        notFound(req, res);
        return;
      }

      if (stat.isDirectory()) {
        if (!decoded.endsWith("/")) {
          send(req, res, 301, {
            Location: pathname + "/" + (search || ""),
            "Content-Type": "text/plain; charset=utf-8",
          }, "Redirecting\n");
          return;
        }
        target = path.join(target, "index.html");
        try {
          stat = await fsp.stat(target);
        } catch {
          notFound(req, res);
          return;
        }
      }
      if (!stat.isFile()) {
        notFound(req, res);
        return;
      }

      let realTarget;
      try {
        realTarget = await fsp.realpath(target);
      } catch {
        notFound(req, res);
        return;
      }
      if (!inside(realTarget)) {
        notFound(req, res);
        return;
      }

      const data = await fsp.readFile(realTarget);
      const extension = path.extname(realTarget).toLowerCase();
      send(req, res, 200, {
        "Content-Type": MIME.get(extension) || "application/octet-stream",
        "Content-Length": data.length,
      }, data);
    } catch (error) {
      try {
        send(req, res, 500, { "Content-Type": "text/plain; charset=utf-8" }, "Server error\n");
      } catch {
        // response already gone
      }
    }
  });

  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  const origin = `http://127.0.0.1:${address.port}`;

  return {
    origin,
    port: address.port,
    requests,
    close: () => new Promise((resolve) => server.close(() => resolve())),
  };
}

/* ------------------------------------------------------------------ *
 * Minimal DevTools protocol client
 * ------------------------------------------------------------------ */

class CdpConnection {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.sessions = new Map();

    ws.addEventListener("message", (event) => this.onMessage(event));
    ws.addEventListener("close", () => this.failAll(new Error("DevTools connection closed")));
    ws.addEventListener("error", () => this.failAll(new Error("DevTools WebSocket error")));
  }

  static async open(wsUrl, timeoutMs = 15000) {
    const ws = new WebSocket(wsUrl);
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        try { ws.close(); } catch { /* already closed */ }
        reject(new Error("DevTools WebSocket open timed out"));
      }, timeoutMs);
      ws.addEventListener("open", () => { clearTimeout(timer); resolve(); }, { once: true });
      ws.addEventListener("error", () => {
        clearTimeout(timer);
        reject(new Error("DevTools WebSocket failed to open"));
      }, { once: true });
    });
    return new CdpConnection(ws);
  }

  onMessage(event) {
    let message;
    try {
      const raw = typeof event.data === "string" ? event.data : Buffer.from(event.data).toString("utf8");
      message = JSON.parse(raw);
    } catch {
      return;
    }

    if (message.id) {
      const pending = this.pending.get(message.id);
      if (!pending) return;
      this.pending.delete(message.id);
      clearTimeout(pending.timer);
      if (message.error) {
        pending.reject(new Error(`${pending.method}: ${message.error.message} (code ${message.error.code})`));
      } else {
        pending.resolve(message.result || {});
      }
      return;
    }

    if (message.method && message.sessionId) {
      const session = this.sessions.get(message.sessionId);
      if (session) session.emit(message.method, message.params || {});
    }
  }

  failAll(error) {
    for (const pending of this.pending.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.pending.clear();
  }

  send(method, params = {}, sessionId = undefined, timeoutMs = 15000) {
    if (this.ws.readyState !== WebSocket.OPEN) {
      return Promise.reject(new Error(`${method}: DevTools connection is not open`));
    }
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`${method}: DevTools call timed out after ${timeoutMs} ms`));
      }, timeoutMs);
      this.pending.set(id, { resolve, reject, method, timer });
      const message = { id, method, params };
      if (sessionId) message.sessionId = sessionId;
      try {
        this.ws.send(JSON.stringify(message));
      } catch (error) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(error);
      }
    });
  }

  close() {
    try {
      this.ws.close();
    } catch {
      // already closed
    }
    this.failAll(new Error("DevTools connection closed"));
  }
}

class PageSession {
  constructor(connection, sessionId) {
    this.connection = connection;
    this.sessionId = sessionId;
    this.listeners = new Map();
    connection.sessions.set(sessionId, this);
  }

  on(method, handler) {
    if (!this.listeners.has(method)) this.listeners.set(method, new Set());
    this.listeners.get(method).add(handler);
    return () => {
      const set = this.listeners.get(method);
      if (set) set.delete(handler);
    };
  }

  emit(method, params) {
    const set = this.listeners.get(method);
    if (!set) return;
    for (const handler of [...set]) {
      try {
        handler(params);
      } catch {
        // A listener must never break the protocol pump.
      }
    }
  }

  send(method, params = {}, timeoutMs = 15000) {
    return this.connection.send(method, params, this.sessionId, timeoutMs);
  }

  event(method, timeoutMs = 15000) {
    let settled = false;
    let timer = null;
    let off = () => {};
    let resolvePromise;
    let rejectPromise;

    const promise = new Promise((resolve, reject) => {
      resolvePromise = resolve;
      rejectPromise = reject;
    });
    // Rejections are handled here so a canceled wait never becomes an
    // unhandled rejection; await still observes them.
    promise.catch(() => {});

    const finish = (fn, value) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      off();
      fn(value);
    };

    timer = setTimeout(() => {
      finish(rejectPromise, new Error(`timed out waiting for ${method}`));
    }, timeoutMs);
    off = this.on(method, (params) => finish(resolvePromise, params));

    return {
      promise,
      cancel: () => finish(rejectPromise, new Error(`wait for ${method} canceled`)),
    };
  }

  dispose() {
    this.connection.sessions.delete(this.sessionId);
    this.listeners.clear();
  }
}

/* ------------------------------------------------------------------ *
 * Page helpers
 * ------------------------------------------------------------------ */

async function evaluate(page, expression, options = {}) {
  const {
    timeout = EVALUATE_TIMEOUT_MS,
    awaitPromise = true,
    userGesture = false,
  } = options;
  const result = await page.send("Runtime.evaluate", {
    expression: typeof expression === "function" ? `(${expression.toString()})()` : String(expression),
    awaitPromise,
    returnByValue: true,
    userGesture,
  }, timeout);
  if (result.exceptionDetails) {
    const exception = result.exceptionDetails.exception;
    const text = exception && (exception.description || exception.value)
      ? exception.description || exception.value
      : result.exceptionDetails.text || "page evaluation failed";
    throw new Error(truncate(text, 4000));
  }
  return result.result ? result.result.value : undefined;
}

async function settle(page, extraMs = 250) {
  try {
    await evaluate(page, String.raw`(async () => {
      try {
        if (document.fonts && document.fonts.ready) await document.fonts.ready;
      } catch (error) {}
      const images = Array.prototype.slice.call(document.images).filter(function (img) {
        return !img.loading || img.loading !== "lazy";
      });
      if (images.length) {
        await new Promise(function (resolve) {
          let left = images.length;
          let finished = false;
          const finish = function () { if (!finished) { finished = true; resolve(); } };
          const tick = function () { if (--left <= 0) finish(); };
          images.forEach(function (img) {
            if (img.complete) tick();
            else {
              img.addEventListener("load", tick, { once: true });
              img.addEventListener("error", tick, { once: true });
            }
          });
          setTimeout(finish, 2500);
        });
      }
      await new Promise(function (resolve) {
        requestAnimationFrame(function () { requestAnimationFrame(resolve); });
      });
      return true;
    })()`, { timeout: 10000 });
  } catch {
    // A page that cannot settle is still audited and reported.
  }
  await sleep(extraMs);
}

async function navigate(page, url, timeout = NAVIGATION_TIMEOUT_MS) {
  const loaded = page.event("Page.loadEventFired", timeout);
  let navigation;
  try {
    navigation = await page.send("Page.navigate", { url }, timeout);
  } catch (error) {
    loaded.cancel();
    throw error;
  }
  if (navigation.errorText) {
    loaded.cancel();
    throw new Error(`navigation to ${url} failed: ${navigation.errorText}`);
  }
  try {
    await loaded.promise;
  } finally {
    loaded.cancel();
  }
  await settle(page);
}

async function reloadPage(page, timeout = NAVIGATION_TIMEOUT_MS) {
  const loaded = page.event("Page.loadEventFired", timeout);
  try {
    await page.send("Page.reload", { ignoreCache: true }, timeout);
    await loaded.promise;
  } finally {
    loaded.cancel();
  }
  await settle(page);
}

function pageAuditExpression(origin) {
  return String.raw`(() => {
    const ORIGIN = ${JSON.stringify(origin)};
    const body = document.body || document.documentElement;
    const doc = document.documentElement;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const layoutWidth = doc.clientWidth || vw;

    const visible = (el) => {
      if (!el || !el.isConnected) return false;
      const style = getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse") return false;
      if (Number(style.opacity) === 0) return false;
      if (el.closest('[aria-hidden="true"]')) return false;
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    };

    const clippedByAncestor = (el, stop) => {
      for (let parent = el.parentElement; parent && parent !== stop; parent = parent.parentElement) {
        const style = getComputedStyle(parent);
        if (style.overflowX !== "visible" || style.overflowY !== "visible") return true;
      }
      return false;
    };

    const text = (body.innerText !== undefined ? body.innerText : body.textContent || "")
      .replace(/\s+/g, " ").trim();
    const headingElements = Array.prototype.slice.call(document.querySelectorAll("h1,h2,h3,h4,h5,h6")).filter(visible);
    const links = Array.prototype.slice.call(document.querySelectorAll("a[href]")).filter(visible);
    const externalLinks = links.filter((link) => {
      try {
        const url = new URL(link.href, location.href);
        return url.origin !== ORIGIN && /^https?:$/.test(url.protocol);
      } catch (error) {
        return false;
      }
    });
    const interactive = Array.prototype.slice.call(document.querySelectorAll(
      'a[href],button,input:not([type="hidden"]),select,textarea,[role="button"],[role="link"],[tabindex]:not([tabindex="-1"])'
    )).filter(visible);
    const images = Array.prototype.slice.call(document.images);
    const brokenImages = images.filter((img) => {
      if (!img.getAttribute("src") && !img.currentSrc) return false;
      return img.complete && img.naturalWidth === 0;
    }).map((img) => ({
      src: (img.currentSrc || img.getAttribute("src") || "").slice(0, 300),
      alt: img.alt || "",
    }));

    const scrollWidth = Math.max(doc.scrollWidth, body.scrollWidth || 0);
    const offenders = [];
    let scanned = 0;
    for (const el of body.querySelectorAll("*")) {
      if (scanned++ > 20000) break;
      if (!visible(el)) continue;
      const rect = el.getBoundingClientRect();
      if (rect.right > layoutWidth + 1) {
        const position = getComputedStyle(el).position;
        if (position !== "fixed" && clippedByAncestor(el, body)) continue;
        offenders.push({
          tag: el.tagName.toLowerCase(),
          id: el.id || "",
          cls: (typeof el.className === "string" ? el.className : "").slice(0, 120),
          left: Math.round(rect.left),
          right: Math.round(rect.right),
          width: Math.round(rect.width),
          position,
        });
      }
    }
    offenders.sort((a, b) => b.right - a.right);

    let foldText = 0;
    let foldImages = 0;
    let walked = 0;
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode()) && walked++ < 20000 && foldText < 2000) {
      const value = node.nodeValue;
      if (!value || !value.trim()) continue;
      const parent = node.parentElement;
      if (!parent || !visible(parent)) continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      const rects = range.getClientRects();
      for (const rect of rects) {
        if (rect.width > 1 && rect.height > 1 && rect.bottom > 0 && rect.top < vh && rect.right > 0 && rect.left < layoutWidth) {
          foldText += value.trim().length;
          break;
        }
      }
    }
    for (const img of images) {
      if (!visible(img)) continue;
      const rect = img.getBoundingClientRect();
      if (rect.bottom > 0 && rect.top < vh) foldImages++;
    }

    const measuredTargets = [];
    const undersized = [];
    for (const el of interactive) {
      const style = getComputedStyle(el);
      const inlineTextLink = el.tagName === "A" &&
        (style.display === "inline" || style.display === "inline-block") &&
        !!el.closest("p,li,span,em,strong");
      if (inlineTextLink) continue;
      measuredTargets.push(el);
      const rect = el.getBoundingClientRect();
      if (rect.width < 24 || rect.height < 24) {
        undersized.push({
          tag: el.tagName.toLowerCase(),
          id: el.id || "",
          cls: (typeof el.className === "string" ? el.className : "").slice(0, 120),
          w: Math.round(rect.width),
          h: Math.round(rect.height),
        });
      }
    }

    const meta = document.querySelector('meta[name="viewport"]');
    const metaContent = meta ? meta.getAttribute("content") || "" : "";

    return {
      url: location.href,
      title: document.title,
      lang: doc.lang || "",
      readyState: document.readyState,
      viewport: {
        width: vw,
        height: vh,
        dpr: window.devicePixelRatio || 1,
      },
      document: {
        scrollWidth,
        scrollHeight: Math.max(doc.scrollHeight, body.scrollHeight || 0),
        textLength: text.length,
        textSample: text.slice(0, 180),
        headings: headingElements.length,
        headingSample: headingElements.slice(0, 6).map(function (el) {
          return el.tagName.toLowerCase() + ": " + (el.innerText || "").trim().slice(0, 80);
        }),
        landmarks: document.querySelectorAll('main,header,footer,nav,[role="main"],[role="banner"],[role="contentinfo"],[role="navigation"]').length,
        links: links.length,
        externalLinks: externalLinks.length,
        interactive: interactive.length,
        images: {
          total: images.length,
          visible: images.filter(visible).length,
          broken: brokenImages.slice(0, 10),
        },
        metaViewport: metaContent,
        hasViewportMeta: !!meta && /width\s*=\s*["']?device-width/i.test(metaContent),
        userScalableNo: /user-scalable\s*=\s*no/i.test(metaContent),
      },
      aboveFold: {
        textLength: foldText,
        images: foldImages,
      },
      overflow: {
        scrollWidth,
        innerWidth: layoutWidth,
        windowWidth: vw,
        offenders: offenders.slice(0, 12),
      },
      tapTargets: {
        total: measuredTargets.length,
        undersizedCount: undersized.length,
        undersized: undersized.slice(0, 10),
      },
    };
  })()`;
}

async function captureScreenshot(page, file, fullPage = false) {
  await sleep(100);

  const params = {
    format: "png",
    fromSurface: true,
    captureBeyondViewport: false,
  };

  if (fullPage) {
    const metrics = await page.send("Page.getLayoutMetrics", {}, 15000);
    const size = metrics.cssContentSize || metrics.contentSize || { width: 1366, height: 900 };
    params.captureBeyondViewport = true;
    params.clip = {
      x: 0,
      y: 0,
      width: Math.max(1, Math.min(Math.ceil(size.width), 20000)),
      height: Math.max(1, Math.min(Math.ceil(size.height), 20000)),
      scale: 1,
    };
  }

  const result = await page.send("Page.captureScreenshot", params, 30000);
  const buffer = Buffer.from(result.data, "base64");
  if (!buffer.length) throw new Error("Chromium returned an empty screenshot");
  await fsp.writeFile(file, buffer);
  const stat = await fsp.stat(file);
  if (!stat.isFile() || stat.size === 0) throw new Error(`screenshot was not written: ${file}`);
  return file;
}

async function pngDimensions(file) {
  const handle = await fsp.open(file, "r");
  try {
    const header = Buffer.alloc(24);
    const { bytesRead } = await handle.read(header, 0, header.length, 0);
    if (bytesRead < 24 || header.toString("ascii", 1, 4) !== "PNG") return null;
    return { width: header.readUInt32BE(16), height: header.readUInt32BE(20) };
  } finally {
    await handle.close();
  }
}

async function awaitFrames(page) {
  await evaluate(page,
    "new Promise(function (resolve) { requestAnimationFrame(function () { requestAnimationFrame(resolve); }); }).then(function () { return true; })",
    { timeout: 3000 }).catch(() => {});
}

async function click(page, selector, options = {}) {
  const { touch = false } = options;
  const label = JSON.stringify(selector);
  const info = await evaluate(page, String.raw`(async () => {
    const el = document.querySelector(${label});
    if (!el) return { error: "no element" };
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    await new Promise(function (resolve) { requestAnimationFrame(function () { requestAnimationFrame(resolve); }); });
    const rect = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    const visible = rect.width > 0 && rect.height > 0 &&
      style.display !== "none" && style.visibility !== "hidden" && Number(style.opacity) !== 0;
    return {
      x: rect.left + rect.width / 2,
      y: rect.top + rect.height / 2,
      width: rect.width,
      height: rect.height,
      visible,
      viewportWidth: window.innerWidth,
      viewportHeight: window.innerHeight,
    };
  })()`, { timeout: 10000 });

  if (!info || info.error) throw new Error(`click(${selector}): ${info ? info.error : "page returned no data"}`);
  if (!info.visible) throw new Error(`click(${selector}): element is not visible`);
  if (info.x < 0 || info.y < 0 || info.x > info.viewportWidth || info.y > info.viewportHeight) {
    throw new Error(`click(${selector}): element center is outside the viewport after scrolling`);
  }

  const point = { x: info.x, y: info.y, button: "left", clickCount: 1 };
  if (touch) {
    await page.send("Input.dispatchTouchEvent", {
      type: "touchStart",
      touchPoints: [{ x: info.x, y: info.y, id: 1, radiusX: 1, radiusY: 1, force: 1 }],
    });
    await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  } else {
    await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: info.x, y: info.y });
    await page.send("Input.dispatchMouseEvent", { type: "mousePressed", ...point, buttons: 1 });
    await page.send("Input.dispatchMouseEvent", { type: "mouseReleased", ...point, buttons: 0 });
  }
  await sleep(20);
  await awaitFrames(page);
}

async function typeText(page, selector, text, options = {}) {
  const { clear = true, touch = false } = options;
  await click(page, selector, { touch });
  const prepared = await evaluate(page, String.raw`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return { error: "no element" };
    el.focus();
    if (${clear}) {
      if (typeof el.select === "function" && typeof el.value === "string") {
        el.select();
      } else if (el.isContentEditable) {
        const range = document.createRange();
        range.selectNodeContents(el);
        const selection = getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
      }
    } else if (typeof el.setSelectionRange === "function" && typeof el.value === "string") {
      const end = el.value.length;
      el.setSelectionRange(end, end);
    }
    return { ok: true };
  })()`, { timeout: 10000 });
  if (!prepared || prepared.error) throw new Error(`type(${selector}): ${prepared ? prepared.error : "page returned no data"}`);
  await page.send("Input.insertText", { text: String(text) });
  await awaitFrames(page);
}

async function selectOption(page, selector, value) {
  const result = await evaluate(page, String.raw`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return { error: "no element" };
    if (el.tagName !== "SELECT") return { error: "element is not a SELECT" };
    const descriptor = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value");
    if (descriptor && descriptor.set) descriptor.set.call(el, ${JSON.stringify(String(value))});
    else el.value = ${JSON.stringify(String(value))};
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    return { value: el.value };
  })()`, { timeout: 10000 });
  if (!result || result.error) throw new Error(`select(${selector}): ${result ? result.error : "page returned no data"}`);
  if (result.value !== String(value)) {
    throw new Error(`select(${selector}): value ${JSON.stringify(value)} is not an available option`);
  }
  await awaitFrames(page);
}

const KEY_MAP = {
  Enter: { key: "Enter", code: "Enter", vk: 13, text: "\r" },
  Tab: { key: "Tab", code: "Tab", vk: 9 },
  Escape: { key: "Escape", code: "Escape", vk: 27 },
  Backspace: { key: "Backspace", code: "Backspace", vk: 8 },
  Delete: { key: "Delete", code: "Delete", vk: 46 },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", vk: 38 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", vk: 40 },
  ArrowLeft: { key: "ArrowLeft", code: "ArrowLeft", vk: 37 },
  ArrowRight: { key: "ArrowRight", code: "ArrowRight", vk: 39 },
  Home: { key: "Home", code: "Home", vk: 36 },
  End: { key: "End", code: "End", vk: 35 },
  " ": { key: " ", code: "Space", vk: 32, text: " " },
};

async function pressKey(page, key) {
  const spec = KEY_MAP[key];
  if (!spec) throw new Error(`press(${key}): supported keys are ${Object.keys(KEY_MAP).join(", ")}`);
  const base = {
    key: spec.key,
    code: spec.code,
    windowsVirtualKeyCode: spec.vk,
    nativeVirtualKeyCode: spec.vk,
  };
  await page.send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...base });
  if (spec.text !== undefined) {
    await page.send("Input.dispatchKeyEvent", { type: "char", text: spec.text, unmodifiedText: spec.text, ...base });
  }
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
  await awaitFrames(page);
}

async function waitFor(page, expression, timeoutMs = 5000, intervalMs = 100) {
  const started = Date.now();
  while (Date.now() - started <= timeoutMs) {
    const value = await evaluate(page, expression, { timeout: 10000 });
    if (value) return value;
    await sleep(intervalMs);
  }
  throw new Error(`waitFor timed out after ${timeoutMs} ms: ${truncate(String(expression), 300)}`);
}

/* ------------------------------------------------------------------ *
 * Collector
 * ------------------------------------------------------------------ */

function createObserver() {
  return {
    consoleErrors: [],
    consoleWarnings: [],
    exceptions: [],
    jsLogErrors: [],
    dialogs: [],
    external: [],
    requests: new Map(),
    httpErrors: [],
    loadFailures: [],
    externalUrls: new Set(),
    documentResponse: null,
    targetCrashed: false,
  };
}

function remoteArgumentText(arg) {
  if (!arg) return "";
  if (arg.value !== undefined) {
    return typeof arg.value === "string" ? arg.value : JSON.stringify(arg.value);
  }
  if (arg.unserializableValue !== undefined) return String(arg.unserializableValue);
  if (arg.description !== undefined) return String(arg.description);
  return String(arg.type || "");
}

function attachObserver(page, observed, origin, viewport) {
  const pushCapped = (list, value, cap = 30) => {
    list.push(value);
    if (list.length > cap) list.shift();
  };

  page.on("Runtime.consoleAPICalled", (params) => {
    const text = truncate((params.args || []).map(remoteArgumentText).join(" "), 1200);
    const entry = { type: params.type, text, url: params.stackTrace?.callFrames?.[0]?.url || "" };
    if (params.type === "error" || params.type === "assert") pushCapped(observed.consoleErrors, entry);
    else if (params.type === "warning") pushCapped(observed.consoleWarnings, entry);
  });

  page.on("Runtime.exceptionThrown", (params) => {
    const details = params.exceptionDetails || {};
    const exception = details.exception || {};
    pushCapped(observed.exceptions, {
      text: truncate(exception.description || details.text || "uncaught exception", 2000),
      url: details.url || "",
      line: details.lineNumber,
      column: details.columnNumber,
    });
  });

  page.on("Log.entryAdded", (params) => {
    const entry = params.entry || {};
    if (entry.level !== "error" && entry.level !== "warning") return;
    const value = {
      source: entry.source || "",
      level: entry.level,
      text: truncate(entry.text || "", 1200),
      url: entry.url || "",
    };
    if (entry.level === "warning") {
      pushCapped(observed.consoleWarnings, value);
    } else if (entry.source !== "network") {
      pushCapped(observed.jsLogErrors, value);
    }
  });

  page.on("Page.javascriptDialogOpening", (params) => {
    pushCapped(observed.dialogs, { type: params.type, message: truncate(params.message || "", 500) });
    page.send("Page.handleJavaScriptDialog", { accept: true }).catch(() => {});
  });

  page.on("Network.requestWillBeSent", (params) => {
    observed.requests.set(params.requestId, {
      url: params.request.url,
      type: params.type,
    });
  });

  page.on("Network.responseReceived", (params) => {
    const response = params.response || {};
    const request = observed.requests.get(params.requestId);
    const url = response.url || request?.url || "";
    if (!url) return;

    if (!observed.documentResponse && params.type === "Document" && url === origin + "/") {
      observed.documentResponse = {
        url,
        status: response.status,
        mimeType: response.mimeType || "",
      };
    }

    if (response.status >= 400) {
      let pathname = "";
      try { pathname = new URL(url).pathname; } catch { /* keep empty */ }
      if (pathname !== "/favicon.ico") {
        pushCapped(observed.httpErrors, { url, status: response.status, type: params.type }, 40);
      }
    }
  });

  page.on("Network.loadingFailed", (params) => {
    if (params.canceled) return;
    const request = observed.requests.get(params.requestId);
    const url = request?.url || "";
    if (!url || params.errorText === "net::ERR_ABORTED") return;
    let pathname = "";
    try { pathname = new URL(url).pathname; } catch { /* keep empty */ }
    if (pathname === "/favicon.ico") return;
    if (observed.externalUrls.has(url)) return;
    pushCapped(observed.loadFailures, {
      url,
      error: params.errorText || "request failed",
      type: request?.type || params.type || "",
    }, 40);
  });

  page.on("Inspector.targetCrashed", () => {
    observed.targetCrashed = true;
    pushCapped(observed.exceptions, { text: "renderer target crashed", url: "", line: null, column: null }, 5);
  });

  page.on("Fetch.requestPaused", (params) => {
    const url = params.request?.url || "";
    let allowed = false;
    try {
      const parsed = new URL(url);
      allowed = parsed.origin === origin ||
        parsed.protocol === "data:" ||
        parsed.protocol === "blob:" ||
        parsed.protocol === "about:";
    } catch {
      allowed = false;
    }

    if (allowed) {
      page.send("Fetch.continueRequest", { requestId: params.requestId }).catch(() => {});
      return;
    }

    observed.externalUrls.add(url);
    pushCapped(observed.external, {
      url,
      resourceType: params.resourceType || "",
      viewport: viewport.name,
    }, 40);
    page.send("Fetch.failRequest", {
      requestId: params.requestId,
      errorReason: "BlockedByClient",
    }).catch(() => {});
  });
}

/* ------------------------------------------------------------------ *
 * Checks
 * ------------------------------------------------------------------ */

function makeCheck(viewport, name, passed, weight, options = {}) {
  return {
    viewport,
    name,
    status: options.skip ? "skipped" : passed ? "passed" : "failed",
    weight,
    hard: !!options.hard,
    detail: truncate(options.detail || "", 2000),
  };
}

function buildGenericChecks(viewport, audit, observed) {
  const checks = [];
  const document = audit.document;
  const overflow = audit.overflow;

  const rootStatus = observed.documentResponse?.status;
  const rootMime = observed.documentResponse?.mimeType || "";
  checks.push(makeCheck(viewport.name, "http_root", rootStatus === 200 && rootMime.includes("text/html"), WEIGHTS.http_root, {
    hard: true,
    detail: `status ${rootStatus ?? "unknown"}, content-type ${rootMime || "unknown"}`,
  }));

  const hasContent = document.textLength >= 120 ||
    (document.textLength >= 40 && (document.images.total > 0 || document.interactive > 0));
  checks.push(makeCheck(viewport.name, "content_present", hasContent, WEIGHTS.content_present, {
    hard: true,
    detail: `visible text ${document.textLength} chars, ${document.images.total} images, ${document.interactive} interactive elements`,
  }));

  checks.push(makeCheck(viewport.name, "no_uncaught_exceptions", observed.exceptions.length === 0, WEIGHTS.no_uncaught_exceptions, {
    hard: true,
    detail: observed.exceptions.length
      ? observed.exceptions.slice(0, 3).map((entry) => oneLine(entry.text, 300)).join(" | ")
      : "",
  }));

  const overflowOk = overflow.scrollWidth <= overflow.innerWidth + 1;
  checks.push(makeCheck(viewport.name, "no_horizontal_overflow", overflowOk, WEIGHTS.no_horizontal_overflow, {
    detail: overflowOk
      ? ""
      : `scrollWidth ${overflow.scrollWidth} > viewport ${overflow.innerWidth}; ` +
        overflow.offenders.slice(0, 4).map((item) =>
          `${item.tag}${item.id ? "#" + item.id : ""}${item.cls ? "." + item.cls.split(/\s+/)[0] : ""} right=${item.right}`
        ).join(", "),
  }));

  const aboveFoldOk = audit.aboveFold.textLength >= 20 || audit.aboveFold.images >= 1;
  checks.push(makeCheck(viewport.name, "above_fold_content", aboveFoldOk, WEIGHTS.above_fold_content, {
    detail: `first screen: ${audit.aboveFold.textLength} text chars, ${audit.aboveFold.images} images`,
  }));

  checks.push(makeCheck(viewport.name, "interactive_elements", document.interactive >= 1, WEIGHTS.interactive_elements, {
    detail: `${document.interactive} visible interactive elements`,
  }));

  const brokenImages = document.images.broken || [];
  const assetProblems = [
    ...brokenImages.map((img) => `broken image ${img.src || "(no src)"}`),
    ...observed.httpErrors.map((entry) => `HTTP ${entry.status} ${entry.url}`),
    ...observed.loadFailures.map((entry) => `${entry.error} ${entry.url}`),
  ];
  checks.push(makeCheck(viewport.name, "asset_integrity", assetProblems.length === 0, WEIGHTS.asset_integrity, {
    detail: assetProblems.slice(0, 5).join(" | "),
  }));

  checks.push(makeCheck(viewport.name, "no_external_requests", observed.external.length === 0, WEIGHTS.no_external_requests, {
    detail: observed.external.length
      ? observed.external.slice(0, 5).map((entry) => entry.url).join(" | ")
      : "",
  }));

  const consoleProblems = observed.consoleErrors.length + observed.jsLogErrors.length;
  checks.push(makeCheck(viewport.name, "console_clean", consoleProblems === 0, WEIGHTS.console_clean, {
    detail: [
      ...observed.consoleErrors,
      ...observed.jsLogErrors,
    ].slice(0, 3).map((entry) => oneLine(entry.text, 300)).join(" | "),
  }));

  checks.push(makeCheck(viewport.name, "title_present", String(audit.title || "").trim().length > 0, WEIGHTS.title_present, {
    detail: oneLine(audit.title, 200),
  }));

  if (viewport.mobile) {
    checks.push(makeCheck(viewport.name, "viewport_meta", document.hasViewportMeta, WEIGHTS.viewport_meta, {
      detail: document.hasViewportMeta
        ? document.metaViewport
        : "missing meta viewport with width=device-width",
    }));

    const layoutWidthOk = Math.abs(audit.viewport.width - viewport.width) <= 1;
    checks.push(makeCheck(viewport.name, "mobile_layout_width", layoutWidthOk, WEIGHTS.mobile_layout_width, {
      detail: `layout viewport ${audit.viewport.width}px, expected ${viewport.width}px`,
    }));

    const tapOk = audit.tapTargets.total > 0 && audit.tapTargets.undersizedCount === 0;
    checks.push(makeCheck(viewport.name, "tap_targets", tapOk, WEIGHTS.tap_targets, {
      skip: audit.tapTargets.total === 0,
      detail: audit.tapTargets.total === 0
        ? "no visible tap targets to measure"
        : tapOk
          ? `${audit.tapTargets.total} targets measured`
          : `${audit.tapTargets.undersizedCount}/${audit.tapTargets.total} under 24x24: ` +
            audit.tapTargets.undersized.slice(0, 6).map((item) =>
              `${item.tag}${item.id ? "#" + item.id : ""} ${item.w}x${item.h}`
            ).join(", "),
    }));
  } else {
    checks.push(makeCheck(viewport.name, "viewport_meta", true, WEIGHTS.viewport_meta, {
      skip: true,
      detail: "mobile-only check",
    }));
    checks.push(makeCheck(viewport.name, "mobile_layout_width", true, WEIGHTS.mobile_layout_width, {
      skip: true,
      detail: "mobile-only check",
    }));
    checks.push(makeCheck(viewport.name, "tap_targets", true, WEIGHTS.tap_targets, {
      skip: true,
      detail: "mobile-only check",
    }));
  }

  return checks;
}

/* ------------------------------------------------------------------ *
 * Optional assertions
 * ------------------------------------------------------------------ */

async function loadAssertions() {
  try {
    await fsp.access(ASSERTIONS_FILE);
  } catch {
    return { present: false, file: ASSERTIONS_FILE };
  }

  try {
    const module = await withTimeout(
      import(pathToFileURL(ASSERTIONS_FILE).href),
      10000,
      "assertions.mjs import timed out",
    );
    const run = typeof module.default === "function" ? module.default : module.run;
    if (typeof run !== "function") {
      throw new Error("assertions.mjs must export a default function or a run function");
    }
    const selected = Array.isArray(module.viewports)
      ? module.viewports.filter((name) => VIEWPORTS.some((viewport) => viewport.name === name))
      : VIEWPORTS.map((viewport) => viewport.name);
    return { present: true, file: ASSERTIONS_FILE, run, viewports: selected };
  } catch (error) {
    return { present: true, file: ASSERTIONS_FILE, error: errorMessage(error) };
  }
}

function assertionApi(page, viewport, context) {
  const usedNames = new Set();

  const uniqueName = (raw) => {
    const base = oneLine(raw || "unnamed", 160) || "unnamed";
    let name = base;
    let suffix = 2;
    while (usedNames.has(name)) name = `${base} (${suffix++})`;
    usedNames.add(name);
    return name;
  };

  return {
    evalJS: (expression) => evaluate(page, expression),
    click: (selector) => click(page, selector, { touch: viewport.mobile }),
    type: (selector, text, options = {}) =>
      typeText(page, selector, text, { ...options, touch: viewport.mobile }),
    select: (selector, value) => selectOption(page, selector, value),
    waitFor: (expression, timeoutMs = 5000) => waitFor(page, expression, timeoutMs),
    press: (key) => pressKey(page, key),
    reload: () => reloadPage(page),
    goto: async (target) => {
      const url = new URL(String(target), context.origin + "/");
      if (url.origin !== context.origin) {
        throw new Error(`goto(${target}): only the site origin is allowed`);
      }
      const current = new URL(await evaluate(page, "location.href"));
      if (current.pathname === url.pathname && current.search === url.search) {
        if (current.hash !== url.hash) {
          await evaluate(page, `location.hash = ${JSON.stringify(url.hash)}; true`, { timeout: 5000 });
          await sleep(150);
        }
        return;
      }
      await navigate(page, url.href);
    },
    check: (name, condition, detail) => {
      if (condition && typeof condition.then === "function") {
        throw new Error("check(): await the condition before passing it");
      }
      const label = uniqueName(name);
      const passed = !!condition;
      context.records.push({
        viewport: viewport.name,
        name: `assert: ${label}`,
        status: passed ? "passed" : "failed",
        weight: ASSERTION_MAX_WEIGHT,
        hard: true,
        detail: passed
          ? truncate(detail || "", 1000)
          : truncate(detail || "condition was falsy", 2000),
      });
      return passed;
    },
    screenshot: async (name = "custom", options = {}) => {
      const safe = String(name).replace(/[^a-zA-Z0-9._-]+/g, "-").replace(/^-+|-+$/g, "") || "custom";
      const file = path.join(context.capturesDir, `${viewport.name}-${safe}.png`);
      await captureScreenshot(page, file, !!options.fullPage);
      return file;
    },
    visible: async (selector) => {
      return !!(await evaluate(page, String.raw`(() => {
        const el = document.querySelector(${JSON.stringify(selector)});
        if (!el) return false;
        const rect = el.getBoundingClientRect();
        const style = getComputedStyle(el);
        return rect.width > 0 && rect.height > 0 && style.display !== "none" &&
          style.visibility !== "hidden" && Number(style.opacity) !== 0;
      })()`));
    },
    count: (selector) => evaluate(page, `document.querySelectorAll(${JSON.stringify(selector)}).length`),
    text: (selector) => evaluate(page, String.raw`(() => {
      const el = document.querySelector(${JSON.stringify(selector)});
      return el ? (el.innerText || el.textContent || "").trim() : null;
    })()`),
    sleep: (ms) => sleep(Math.max(0, Math.min(Number(ms) || 0, 10000))),
    width: viewport.width,
    height: viewport.height,
    mobile: viewport.mobile,
    viewport: viewport.name,
    origin: context.origin,
  };
}

async function runAssertions(run, page, viewport, context) {
  const checks = [];
  const api = assertionApi(page, viewport, { ...context, records: checks });
  let error = null;
  try {
    await withTimeout(
      Promise.resolve().then(() => run(api)),
      ASSERTION_TIMEOUT_MS,
      "assertions run",
    );
  } catch (failure) {
    error = errorMessage(failure);
  }

  // Keep functional assertions important without letting a long assertion
  // script crowd out the generic layout and runtime checks.
  if (checks.length) {
    const weight = Math.max(2, Math.min(
      ASSERTION_MAX_WEIGHT,
      Math.round(ASSERTION_TOTAL_WEIGHT / checks.length),
    ));
    for (const check of checks) check.weight = weight;
  }

  return { checks, error };
}

/* ------------------------------------------------------------------ *
 * Site fingerprint
 * ------------------------------------------------------------------ */

async function treeFingerprint(root) {
  const lines = [];
  let entriesSeen = 0;

  async function walk(directory, relative) {
    const entries = await fsp.readdir(directory, { withFileTypes: true }).catch(() => []);
    entries.sort((a, b) => a.name.localeCompare(b.name));
    for (const entry of entries) {
      if (++entriesSeen > 20000) {
        lines.push(`${relative}|truncated`);
        return;
      }
      const rel = relative ? `${relative}/${entry.name}` : entry.name;
      const absolute = path.join(directory, entry.name);
      if (entry.isSymbolicLink()) {
        lines.push(`${rel}|link|${await fsp.readlink(absolute).catch(() => "?")}`);
      } else if (entry.isDirectory()) {
        lines.push(`${rel}/|dir`);
        await walk(absolute, rel);
      } else if (entry.isFile()) {
        const stat = await fsp.stat(absolute).catch(() => null);
        if (stat) lines.push(`${rel}|file|${stat.size}|${stat.mtimeMs}|${stat.mode}`);
      }
    }
  }

  await walk(root, "");
  return createHash("sha256").update(lines.join("\n")).digest("hex");
}

/* ------------------------------------------------------------------ *
 * Main
 * ------------------------------------------------------------------ */

function usage() {
  return "usage: ./check /absolute/path/to/site";
}

function errorResult(message, extra = {}) {
  return {
    tool: TOOL,
    version: TOOL_VERSION,
    ok: false,
    score: 0,
    error: message,
    checks: [],
    ...extra,
  };
}

async function run(siteInput) {
  const startedAt = new Date();
  const started = Date.now();
  const cleanup = [];

  let siteReal;
  try {
    siteReal = await fsp.realpath(siteInput);
  } catch {
    return { code: 2, result: errorResult(`site directory does not exist: ${siteInput}`) };
  }
  const stat = await fsp.stat(siteReal).catch(() => null);
  if (!stat || !stat.isDirectory()) {
    return { code: 2, result: errorResult(`site path is not a directory: ${siteInput}`) };
  }

  const siteFingerprintBefore = await treeFingerprint(siteReal).catch(() => null);

  let server;
  let chromium;
  let connection;
  const profileDir = tempProfileDir();
  cleanup.push(async () => fsp.rm(profileDir, { recursive: true, force: true }));

  const capturesRoot = path.join(path.dirname(siteReal), "captures");
  const runId = startedAt.toISOString().replace(/[:.]/g, "-") + "-" + randomBytes(3).toString("hex");
  const capturesDir = path.join(capturesRoot, runId);

  try {
    await fsp.mkdir(capturesDir, { recursive: true });
    server = await startStaticServer(siteReal);
    cleanup.push(() => server.close());

    chromium = await launchChromium(profileDir);
    cleanup.push(async () => {
      try { chromium.process.kill("SIGKILL"); } catch { /* already gone */ }
    });

    connection = await CdpConnection.open(chromium.wsUrl, 15000);
    cleanup.push(() => connection.close());
    cleanup.push(async () => {
      try {
        await connection.send("Browser.close", {}, undefined, 2000);
      } catch {
        // The browser normally closes the socket before answering.
      }
      await waitForProcessExit(chromium.process, 5000);
    });

    const version = await connection.send("Browser.getVersion", {}, undefined, 10000);
    const desktopUserAgent = version.userAgent || "";
    const majorMatch = desktopUserAgent.match(/(?:Headless)?Chrome\/(\d+)/);
    const chromeMajor = majorMatch ? majorMatch[1] : "159";
    const mobileUserAgent =
      `Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) ` +
      `Chrome/${chromeMajor}.0.0.0 Mobile Safari/537.36`;

    const assertions = await loadAssertions();
    const records = [];
    const viewportResults = [];

    if (assertions.error) {
      records.push({
        viewport: null,
        name: "assertions_module",
        status: "failed",
        weight: 0,
        hard: true,
        detail: assertions.error,
      });
    }

    for (const viewport of VIEWPORTS) {
      const observed = createObserver();
      const viewportResult = {
        name: viewport.name,
        width: viewport.width,
        height: viewport.height,
        mobile: viewport.mobile,
        captures: { viewport: null, fullPage: null },
        console: { errors: [], warnings: [], exceptions: [], dialogs: [] },
        network: { externalRequests: [], httpErrors: [], loadFailures: [], document: null },
        audit: null,
        assertionChecks: [],
        errors: [],
      };
      viewportResults.push(viewportResult);

      let targetId = null;
      let browserContextId = null;
      let page = null;

      try {
        const context = await connection.send("Target.createBrowserContext", {
          disposeOnDetach: false,
        }, undefined, 15000);
        browserContextId = context.browserContextId;
        const created = await connection.send("Target.createTarget", {
          url: "about:blank",
          browserContextId,
        }, undefined, 15000);
        targetId = created.targetId;
        const attached = await connection.send("Target.attachToTarget", {
          targetId,
          flatten: true,
        }, undefined, 15000);
        page = new PageSession(connection, attached.sessionId);

        await Promise.all([
          page.send("Page.enable"),
          page.send("Runtime.enable"),
          page.send("Log.enable"),
          page.send("Network.enable"),
          page.send("Network.setCacheDisabled", { cacheDisabled: true }),
          page.send("Fetch.enable", { patterns: [{ urlPattern: "*", requestStage: "Request" }] }),
        ]);

        attachObserver(page, observed, server.origin, viewport);

        await page.send("Emulation.setUserAgentOverride", {
          userAgent: viewport.mobile ? mobileUserAgent : desktopUserAgent,
          acceptLanguage: "en-US,en",
          platform: viewport.mobile ? "Linux armv8l" : "Linux x86_64",
        });
        await page.send("Emulation.setDeviceMetricsOverride", {
          width: viewport.width,
          height: viewport.height,
          deviceScaleFactor: 1,
          mobile: viewport.mobile,
          screenWidth: viewport.width,
          screenHeight: viewport.height,
          positionX: 0,
          positionY: 0,
          dontSetVisibleSize: false,
          ...(viewport.mobile ? { screenOrientation: { type: "portraitPrimary", angle: 0 } } : {}),
        });
        await page.send("Emulation.setTouchEmulationEnabled", {
          enabled: viewport.mobile,
          maxTouchPoints: viewport.mobile ? 5 : 1,
        });

        await navigate(page, server.origin + "/");
      } catch (error) {
        records.push(makeCheck(viewport.name, "navigation", false, WEIGHTS.navigation, {
          hard: true,
          detail: errorMessage(error),
        }));
        viewportResult.errors.push(errorMessage(error));
        if (page) {
          page.dispose();
          page = null;
        }
        if (targetId) {
          await connection.send("Target.closeTarget", { targetId }, undefined, 10000).catch(() => {});
        }
        if (browserContextId) {
          await connection.send("Target.disposeBrowserContext", { browserContextId }, undefined, 10000).catch(() => {});
        }
        continue;
      }

      records.push(makeCheck(viewport.name, "navigation", true, WEIGHTS.navigation, { hard: true }));

      let audit;
      try {
        audit = await evaluate(page, pageAuditExpression(server.origin), { timeout: 20000 });
        viewportResult.audit = audit;
      } catch (error) {
        records.push(makeCheck(viewport.name, "page_audit", false, 0, {
          hard: true,
          detail: errorMessage(error),
        }));
        viewportResult.errors.push(errorMessage(error));
        audit = null;
      }

      try {
        viewportResult.captures.viewport = await captureScreenshot(
          page,
          path.join(capturesDir, `${viewport.name}.png`),
          false,
        );
        const size = await pngDimensions(viewportResult.captures.viewport);
        const sizeOk = !!size && size.width === viewport.width && size.height === viewport.height;
        records.push(makeCheck(viewport.name, "screenshot_dimensions", sizeOk, WEIGHTS.screenshot_dimensions, {
          hard: true,
          detail: size ? `${size.width}x${size.height}, expected ${viewport.width}x${viewport.height}` : "unreadable PNG",
        }));
      } catch (error) {
        records.push(makeCheck(viewport.name, "screenshot", false, 0, {
          hard: true,
          detail: errorMessage(error),
        }));
        viewportResult.errors.push(errorMessage(error));
      }

      try {
        viewportResult.captures.fullPage = await captureScreenshot(
          page,
          path.join(capturesDir, `${viewport.name}-full.png`),
          true,
        );
      } catch (error) {
        viewportResult.errors.push(`full-page screenshot: ${errorMessage(error)}`);
      }

      if (assertions.present && !assertions.error) {
        if (assertions.viewports.includes(viewport.name)) {
          const outcome = await runAssertions(assertions.run, page, viewport, {
            origin: server.origin,
            capturesDir,
          });
          viewportResult.assertionChecks = outcome.checks;
          records.push(...outcome.checks);
          if (outcome.error) {
            records.push(makeCheck(viewport.name, "assertions", false, 0, {
              hard: true,
              detail: outcome.error,
            }));
          }
        } else {
          records.push(makeCheck(viewport.name, "assertions", true, 0, {
            skip: true,
            detail: "not selected by assertions.mjs viewports",
          }));
        }
      }

      if (audit) {
        records.push(...buildGenericChecks(viewport, audit, observed));
      }

      viewportResult.console = {
        errors: observed.consoleErrors,
        warnings: observed.consoleWarnings,
        exceptions: observed.exceptions,
        dialogs: observed.dialogs,
      };
      viewportResult.network = {
        externalRequests: observed.external,
        httpErrors: observed.httpErrors,
        loadFailures: observed.loadFailures,
        document: observed.documentResponse,
      };

      page.dispose();
      await connection.send("Target.closeTarget", { targetId }, undefined, 10000).catch(() => {});
      targetId = null;
      await connection.send("Target.disposeBrowserContext", { browserContextId }, undefined, 10000).catch(() => {});
      browserContextId = null;
    }

    const siteFingerprintAfter = await treeFingerprint(siteReal).catch(() => null);
    const siteUnmodified = siteFingerprintBefore !== null && siteFingerprintAfter !== null
      ? siteFingerprintBefore === siteFingerprintAfter
      : null;
    if (siteUnmodified === false) {
      records.push({
        viewport: null,
        name: "site_unmodified",
        status: "failed",
        weight: 0,
        hard: true,
        detail: "site tree fingerprint changed during the run",
      });
    }

    const applicable = records.filter((record) => record.status !== "skipped");
    const totalWeight = applicable.reduce((sum, record) => sum + (record.weight || 0), 0);
    const passedWeight = applicable
      .filter((record) => record.status === "passed")
      .reduce((sum, record) => sum + (record.weight || 0), 0);
    let score = totalWeight ? Math.round((passedWeight / totalWeight) * 100) : 0;

    // A page that did not load, did not return HTML at the site root, or has
    // no visible content cannot be ranked on secondary quality checks.
    const fatalChecks = new Set(["navigation", "http_root", "content_present", "page_audit"]);
    if (records.some((record) => record.status === "failed" && fatalChecks.has(record.name))) {
      score = 0;
    }
    const hardFailures = records
      .filter((record) => record.status === "failed" && record.hard)
      .map((record) => ({ viewport: record.viewport, name: record.name, detail: record.detail }));
    const counts = {
      passed: records.filter((record) => record.status === "passed").length,
      failed: records.filter((record) => record.status === "failed").length,
      skipped: records.filter((record) => record.status === "skipped").length,
    };
    const ok = hardFailures.length === 0;
    const requests = server.requests || [];

    const captureFiles = await fsp.readdir(capturesDir)
      .then((names) => names.filter((name) => name.endsWith(".png")).sort()
        .map((name) => path.join(capturesDir, name)))
      .catch(() => []);

    return {
      code: ok ? 0 : 1,
      result: {
        tool: TOOL,
        version: TOOL_VERSION,
        site: siteReal,
        siteInput,
        origin: server.origin,
        startedAt: startedAt.toISOString(),
        durationMs: Date.now() - started,
        browser: {
          binary: chromium.binary,
          product: version.product || "",
        },
        ok,
        score,
        scoreFormula: "round(100 * passedWeight / applicableWeight); 0 when load/content failed",
        hardFailures,
        counts,
        viewports: viewportResults,
        assertions: {
          present: assertions.present,
          file: assertions.file,
          viewports: assertions.present ? assertions.viewports || [] : [],
          ...(assertions.error ? { error: assertions.error } : {}),
        },
        siteUnmodified,
        captures: {
          directory: capturesDir,
          files: captureFiles,
        },
        server: {
          requests: requests.length,
          nonOk: requests.filter((entry) => entry.status >= 400).slice(0, 10),
        },
        checks: records,
      },
    };
  } finally {
    for (const task of cleanup.reverse()) {
      try {
        await task();
      } catch {
        // Best-effort cleanup only.
      }
    }
  }
}

async function main() {
  const args = process.argv.slice(2);
  if (args.length !== 1) {
    const message = args.length === 0 ? "missing site directory" : "expected exactly one site directory";
    console.log(JSON.stringify(errorResult(`${message}; ${usage()}`), null, 2));
    console.error(`${message}; ${usage()}`);
    return 2;
  }

  const siteInput = args[0];
  if (siteInput.startsWith("-")) {
    console.log(JSON.stringify(errorResult(`unknown option: ${siteInput}; ${usage()}`), null, 2));
    console.error(`unknown option: ${siteInput}; ${usage()}`);
    return 2;
  }

  try {
    const outcome = await run(siteInput);
    console.log(JSON.stringify(outcome.result, null, 2));
    return outcome.code;
  } catch (error) {
    const message = errorMessage(error);
    console.log(JSON.stringify(errorResult(message, {
      siteInput,
      durationMs: null,
    }), null, 2));
    console.error(message);
    return 2;
  }
}

process.exitCode = await main();

/*
 * Assertion API (assertions.mjs, default export or `run`):
 *
 *   export default async function (api) { ... }
 *   export const viewports = ["mobile", "desktop"]; // optional filter
 *
 *   api.evalJS(expression)       evaluate in the page; promises awaited,
 *                                result returned by value. Functions are
 *                                stringified and called.
 *   api.click(selector)          scroll into view, then real mouse click.
 *   api.type(selector, text, {clear = true})
 *                                focus via click, replace/append text with a
 *                                real insertText event.
 *   api.select(selector, value)  set a <select> and fire input/change.
 *   api.waitFor(expression, timeoutMs = 5000)
 *                                poll until the expression is truthy.
 *   api.press(key)               Enter, Tab, Escape, Backspace, Delete,
 *                                ArrowUp/Down/Left/Right, Home, End, Space.
 *   api.reload()                 reload and wait for load.
 *   api.goto(pathOrUrl)          navigate inside the site origin only.
 *   api.check(name, condition, detail)
 *                                record a functional assertion. A failed
 *                                check is a hard failure (exit 1). Await any
 *                                async value before passing it as condition.
 *   api.screenshot(name, {fullPage = false})
 *                                extra capture under captures/<run>/.
 *   api.visible(selector), api.count(selector), api.text(selector)
 *   api.sleep(ms)
 *   api.width, api.height, api.mobile, api.viewport, api.origin
 *
 * Assertions run once per viewport after the initial capture. The page is
 * already at the site root when the function starts.
 */
