// A local stand-in for Vercel: `node dev.js [port]` serves public/ and the
// api/ functions (Web Request/Response, as Vercel runs them), with listings
// kept in memory unless the Upstash variables are set.

import { realpathSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, join, normalize, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import * as fluxer from "./api/fluxer.js";
import * as heartbeat from "./routes/heartbeat.js";
import * as servers from "./routes/servers.js";
import { readLimits } from "./lib/limits.js";
import { kind } from "./lib/store.js";

const root = fileURLToPath(new URL("./public/", import.meta.url));
const routes = { "/api/fluxer": fluxer, "/api/heartbeat": heartbeat, "/api/servers": servers };
const types = { ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png", ".jpg": "image/jpeg", ".ttf": "font/ttf" };
const POSITIVE_INT = /^\d+$/;

function readStreamBounded(req, maxBytes) {
  return new Promise((ok, fail) => {
    const cl = req.headers["content-length"];
    if (typeof cl === "string" && POSITIVE_INT.test(cl.trim()) && Number(cl.trim()) > maxBytes) {
      req.pause();
      ok(null);
      return;
    }
    const parts = [];
    let total = 0;
    let settled = false;
    const done = (fn, value) => {
      if (settled) return;
      settled = true;
      req.off("data", onData);
      req.off("end", onEnd);
      req.off("error", onError);
      req.off("aborted", onAborted);
      fn(value);
    };
    const onData = (chunk) => {
      total += chunk.length;
      if (total > maxBytes) {
        parts.length = 0;
        req.pause();
        done(ok, null);
        return;
      }
      parts.push(chunk);
    };
    const onEnd = () => done(ok, Buffer.concat(parts, total));
    const onError = (err) => done(fail, err);
    const onAborted = () => done(fail, new Error("request aborted"));
    req.on("data", onData);
    req.on("end", onEnd);
    req.on("error", onError);
    req.on("aborted", onAborted);
  });
}

export function createDevServer() {
  return createServer(async (req, res) => {
    try {
      const url = new URL(req.url, `http://${req.headers.host || "127.0.0.1"}`);
      const route = routes[url.pathname];
      if (route) {
        const handler = route[req.method];
        if (!handler) {
          res.writeHead(405).end();
          return;
        }
        let body;
        if (req.method !== "GET" && req.method !== "HEAD") {
          const { maxBodyBytes } = readLimits();
          body = await readStreamBounded(req, maxBodyBytes);
          if (body === null) {
            // Suppress any socket reset error emitted while tearing down an oversized upload.
            req.on("error", () => {});
            res.writeHead(413, {
              "Content-Type": "application/json",
              "Cache-Control": "no-store",
              Connection: "close",
            });
            res.end(JSON.stringify({ error: "too big" }), () => {
              req.destroy();
            });
            return;
          }
        }
        const headers = new Headers(req.headers);
        const remote = req.socket.remoteAddress || "";
        headers.delete("x-vercel-forwarded-for");
        headers.set("x-real-ip", remote);
        headers.set("x-forwarded-for", remote);
        const out = await handler(new Request(url, { method: req.method, headers, body }));
        res.writeHead(out.status, Object.fromEntries(out.headers));
        res.end(Buffer.from(await out.arrayBuffer()));
        return;
      }
      const path = normalize(join(root, url.pathname === "/" ? "index.html" : url.pathname));
      if (!path.startsWith(root)) {
        res.writeHead(403).end();
        return;
      }
      const data = await readFile(path);
      res.writeHead(200, { "Content-Type": types[extname(path)] || "application/octet-stream" }).end(data);
    } catch (e) {
      if (!res.headersSent) {
        res.writeHead(e.code === "ENOENT" ? 404 : 500).end(String(e.code === "ENOENT" ? "not found" : e));
      } else if (!res.writableEnded) {
        res.destroy();
      }
    }
  });
}

function samePath(a, b) {
  let pa = resolve(a);
  let pb = resolve(b);
  try {
    pa = realpathSync(pa);
    pb = realpathSync(pb);
  } catch {}
  return process.platform === "win32" ? pa.toLowerCase() === pb.toLowerCase() : pa === pb;
}

if (process.argv[1] && samePath(process.argv[1], fileURLToPath(import.meta.url))) {
  const port = Number(process.argv[2] || 3000);
  createDevServer().listen(port, () => console.log(`sixm list on http://127.0.0.1:${port} (listings in ${kind})`));
}
