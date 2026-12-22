import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import { join } from "node:path";
import { test } from "node:test";
import { BINARY, fakeApp, startSidecar, tempDir, TOKEN } from "./harness.mjs";

const READ_TOOLS = ["list_accounts", "list_rules", "read_message", "search_messages"];
const TOOLS = ["create_reply_draft", ...READ_TOOLS, "send_reply"].sort();
// The app and the sidecar are released together, under the version of the Cargo workspace.
const VERSION = readFileSync(new URL("../../Cargo.toml", import.meta.url), "utf8").match(
  /\[workspace\.package\]\s+version = "([^"]+)"/
)[1];
const DRAFT = { message_id: 7, mode: "reply", body: "Thanks.", request_id: "req-1" };
const echo = (request) => ({ result: { method: request.method, params: request.params } });

const finished = async (sidecar) => {
  const end = await sidecar.close();
  assert.equal(end.code, 0, end.stderr);
  assert.equal(end.network, "", "the sidecar tried to use the network");
  assert.equal(end.leftover, "");
  assert.equal(end.unread, 0);
  assert.ok(!end.stderr.includes(TOKEN));
  return end;
};

test("initialize and tools/list describe which tools write", async () => {
  const sidecar = startSidecar(["--data-dir", tempDir()]);
  const init = await sidecar.initialize();
  assert.equal(init.result.serverInfo.name, "outlook-desktop");
  assert.equal(init.result.serverInfo.version, VERSION);
  const { result } = await sidecar.request("tools/list");
  assert.deepEqual(result.tools.map((tool) => tool.name).sort(), TOOLS);
  for (const tool of result.tools) {
    assert.equal(tool.annotations.readOnlyHint, READ_TOOLS.includes(tool.name), tool.name);
    assert.equal(tool.annotations.destructiveHint, tool.name === "send_reply", tool.name);
  }
  await finished(sidecar);
});

test("each tool forwards its arguments with the token of the app", async () => {
  const app = await fakeApp(echo);
  const sidecar = startSidecar(["--data-dir", app.dir]);
  await sidecar.initialize();
  const calls = [
    ["list_accounts", {}, {}],
    ["search_messages", { query: "is:unread" }, { query: "is:unread", limit: 20 }],
    ["read_message", { id: 7 }, { id: 7, max_chars: 10000 }],
    ["list_rules", {}, {}],
    ["create_reply_draft", DRAFT, DRAFT],
    ["send_reply", { draft_id: 3, revision: 1 }, { draft_id: 3, revision: 1 }],
  ];
  for (const [name, args, forwarded] of calls) {
    const { isError, text } = await sidecar.call(name, args);
    assert.equal(isError, false, text);
    assert.deepEqual(JSON.parse(text), { method: name, params: forwarded });
    assert.ok(!text.includes(TOKEN));
  }
  assert.deepEqual(app.requests.map((r) => [r.v, r.token]), calls.map(() => [1, TOKEN]));
  await finished(sidecar);
  await app.close();
});

test("arguments outside the schema never reach the app", async () => {
  const app = await fakeApp(echo);
  const sidecar = startSidecar(["--data-dir", app.dir]);
  await sidecar.initialize();
  for (const [name, args] of [
    ["search_messages", { limit: 51 }],
    ["read_message", { id: 1, max_chars: 40001 }],
    ["create_reply_draft", { ...DRAFT, to: ["someone@example.com"] }],
    ["create_reply_draft", { ...DRAFT, mode: "forward" }],
    ["create_reply_draft", { ...DRAFT, request_id: "has space" }],
    ["send_reply", { draft_id: 3, revision: 1, bcc: "someone@example.com" }],
  ]) {
    const { reply } = await sidecar.call(name, args);
    assert.ok(reply.error || reply.result.isError, JSON.stringify(reply));
  }
  assert.equal(app.requests.length, 0);
  await finished(sidecar);
  await app.close();
});

test("a refusal by the app is reported as a tool error", async () => {
  const app = await fakeApp(() => ({ error: { code: "MCP_DISABLED", message: "MCP access is turned off." } }));
  const sidecar = startSidecar(["--data-dir", app.dir]);
  await sidecar.initialize();
  const { isError, text } = await sidecar.call("list_accounts", {});
  assert.equal(isError, true);
  assert.equal(text, "MCP_DISABLED: MCP access is turned off.");
  await finished(sidecar);
  await app.close();
});

test("a send whose answer is lost is unknown, never an invitation to retry", async () => {
  for (const code of ["TIMEOUT", "INTERNAL"]) {
    const app = await fakeApp(() => ({ error: { code, message: "lost" } }));
    const sidecar = startSidecar(["--data-dir", app.dir]);
    await sidecar.initialize();
    const { isError, text } = await sidecar.call("send_reply", { draft_id: 3, revision: 1 });
    assert.equal(isError, false, text);
    assert.equal(JSON.parse(text).result, "unknown");
    assert.match(text, /Do not retry/);
    await finished(sidecar);
    await app.close();
  }
});

test("a connection that dies after the send request is also unknown", async () => {
  const dir = tempDir();
  const address = join(dir, "mcp.sock");
  const server = net.createServer((socket) => socket.once("data", () => socket.destroy()));
  await new Promise((resolve) => server.listen(address, resolve));
  writeFileSync(join(dir, "mcp-ipc.json"), JSON.stringify({ v: 1, address, token: TOKEN }));
  const sidecar = startSidecar(["--data-dir", dir]);
  await sidecar.initialize();
  const { text } = await sidecar.call("send_reply", { draft_id: 3, revision: 1 });
  assert.equal(JSON.parse(text).result, "unknown");
  await finished(sidecar);
  await new Promise((resolve) => server.close(resolve));
  rmSync(dir, { recursive: true, force: true });
});

test("a closed app is APP_NOT_RUNNING, with or without a leftover endpoint file", async () => {
  const dir = tempDir();
  const sidecar = startSidecar(["--data-dir", dir]);
  await sidecar.initialize();
  assert.match((await sidecar.call("list_accounts", {})).text, /^APP_NOT_RUNNING:/);
  writeFileSync(join(dir, "mcp-ipc.json"), JSON.stringify({ v: 1, address: join(dir, "gone.sock"), token: TOKEN }));
  const stale = await sidecar.call("list_accounts", {});
  assert.match(stale.text, /^APP_NOT_RUNNING:/);
  assert.ok(!stale.text.includes(dir) && !stale.text.includes(TOKEN));
  await finished(sidecar);
  rmSync(dir, { recursive: true, force: true });
});

test("input is cut into lines correctly, even inside a character", async () => {
  const app = await fakeApp(echo);
  const sidecar = startSidecar(["--data-dir", app.dir]);
  await sidecar.initialize();
  const request = { jsonrpc: "2.0", id: 50, method: "tools/call", params: { name: "search_messages", arguments: { query: "hóa đơn" } } };
  const bytes = Buffer.from(`\n${JSON.stringify(request)}\n`);
  const middle = bytes.indexOf(Buffer.from("ó")) + 1;
  sidecar.write(bytes.subarray(0, middle));
  await new Promise((resolve) => setTimeout(resolve, 50));
  sidecar.write(bytes.subarray(middle));
  const reply = await sidecar.read();
  assert.equal(JSON.parse(reply.result.content[0].text).params.query, "hóa đơn");
  await finished(sidecar);
  await app.close();
});

test("bad and oversized lines are answered and do not stop the server", async () => {
  const sidecar = startSidecar(["--data-dir", tempDir()]);
  await sidecar.initialize();
  sidecar.write("{not json\n");
  assert.equal((await sidecar.read()).error.code, -32700);
  sidecar.write("[1,2]\n");
  assert.equal((await sidecar.read()).error.code, -32700);
  sidecar.write(`${"a".repeat(2 * 1024 * 1024)}\n`);
  assert.equal((await sidecar.read()).error.code, -32600);
  assert.ok((await sidecar.request("ping")).result);
  await finished(sidecar);
});

test("files in the working directory do not configure the executable", { skip: !BINARY }, async () => {
  const home = tempDir();
  const dir = join(home, "Library", "Application Support", "OutlookDesktop");
  mkdirSync(dir, { recursive: true });
  const work = tempDir();
  writeFileSync(join(work, ".env"), "OUTLOOK_MCP_DATA_DIR=/tmp/om-from-dotenv\n");
  writeFileSync(join(work, "bunfig.toml"), 'preload = ["./missing.js"]\n');
  writeFileSync(join(home, "mcp-ipc.json"), "{}");
  const sidecar = startSidecar([], { cwd: work, env: { HOME: home } });
  await sidecar.initialize();
  // The app is absent from the default folder, so this must stay the answer.
  writeFileSync(join(work, "mcp-ipc.json"), "{}");
  assert.match((await sidecar.call("list_accounts", {})).text, /^APP_NOT_RUNNING:/);
  await finished(sidecar);
});
