// Runs the built sidecar against a stand-in for the app's local socket.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const here = (path) => fileURLToPath(new URL(path, import.meta.url));
export const BUNDLE = here("../dist/outlook-mcp.mjs");
export const PRELOAD = here("./no-network.mjs");
export const TOKEN = "t".repeat(64);

/** `OUTLOOK_MCP_BIN` runs the same tests against a compiled or packaged executable. */
export const BINARY = process.env.OUTLOOK_MCP_BIN;

export function tempDir() {
  // Unix socket paths are limited to about 100 bytes.
  return mkdtempSync("/tmp/om-");
}

export async function fakeApp(answer) {
  const dir = tempDir();
  const address = join(dir, "mcp.sock");
  const requests = [];
  const server = net.createServer((socket) => {
    let text = "";
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => {
      text += chunk;
      if (!text.includes("\n")) return;
      const request = JSON.parse(text);
      requests.push(request);
      socket.end(`${JSON.stringify({ id: request.id, ...answer(request) })}\n`);
    });
  });
  await new Promise((resolve) => server.listen(address, resolve));
  writeFileSync(join(dir, "mcp-ipc.json"), JSON.stringify({ v: 1, address, token: TOKEN }), { mode: 0o600 });
  return {
    dir,
    requests,
    async close() {
      await new Promise((resolve) => server.close(resolve));
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

export function startSidecar(args, { env = {}, cwd } = {}) {
  const logDir = tempDir();
  const log = join(logDir, "network.log");
  const [command, argv] = BINARY ? [BINARY, args] : [process.execPath, ["--import", PRELOAD, BUNDLE, ...args]];
  const child = spawn(command, argv, {
    cwd,
    env: { PATH: process.env.PATH, HOME: logDir, OUTLOOK_MCP_TEST_LOG: log, ...env },
  });
  let stdout = "";
  let stderr = "";
  const waiting = [];
  const answers = [];
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => (stderr += chunk));
  child.stdout.on("data", (chunk) => {
    stdout += chunk;
    const parts = stdout.split("\n");
    stdout = parts.pop();
    for (const line of parts) {
      // Anything that is not a JSON-RPC message fails here.
      const message = JSON.parse(line);
      if (message.jsonrpc !== "2.0") throw new Error(`not JSON-RPC: ${line}`);
      const next = waiting.shift();
      if (next) next(message);
      else answers.push(message);
    }
  });
  const exited = new Promise((resolve) => child.on("close", resolve));
  const read = () =>
    answers.length
      ? Promise.resolve(answers.shift())
      : new Promise((resolve, reject) => {
          const timer = setTimeout(() => reject(new Error(`no answer; stderr: ${stderr}`)), 15_000);
          waiting.push((message) => {
            clearTimeout(timer);
            resolve(message);
          });
        });
  let id = 0;
  return {
    write: (bytes) => child.stdin.write(bytes),
    read,
    async request(method, params) {
      const request = { jsonrpc: "2.0", id: ++id, method, params };
      child.stdin.write(`${JSON.stringify(request)}\n`);
      const reply = await read();
      if (reply.id !== request.id) throw new Error(`unexpected id ${reply.id}`);
      return reply;
    },
    async initialize() {
      const reply = await this.request("initialize", {
        protocolVersion: "2025-06-18",
        capabilities: {},
        clientInfo: { name: "test", version: "1" },
      });
      child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" })}\n`);
      return reply;
    },
    async call(name, args) {
      const reply = await this.request("tools/call", { name, arguments: args });
      return { isError: Boolean(reply.result?.isError), text: reply.result?.content[0].text, reply };
    },
    async close() {
      child.stdin.end();
      const code = await exited;
      const network = existsSync(log) ? readFileSync(log, "utf8") : "";
      rmSync(logDir, { recursive: true, force: true });
      return { code, stderr, network, leftover: stdout, unread: answers.length };
    },
  };
}
