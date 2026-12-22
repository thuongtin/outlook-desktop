/**
 * The stdio transport mcp-use does not have: each JSON-RPC line from stdin goes
 * to `server.fetch`, and each answer comes back as one line on stdout.
 */
const MAX_LINE_BYTES = 1024 * 1024;
const ENDPOINT = "http://localhost/mcp";

type Fetch = (request: Request) => Promise<Response>;

interface Output {
  write(chunk: string, callback: (error?: Error | null) => void): unknown;
}

interface Message {
  id?: unknown;
  method?: unknown;
  result?: { protocolVersion?: unknown };
}

/** What the server told us that later requests must repeat. */
interface Session {
  id?: string;
  protocolVersion?: string;
}

/** Lines are cut on the newline byte and decoded whole, so no character is split. */
async function* lines(input: AsyncIterable<Buffer>): AsyncGenerator<string | null> {
  let parts: Buffer[] = [];
  let size = 0;
  let skipping = false;
  for await (let chunk of input) {
    for (let at = chunk.indexOf(10); at >= 0; at = chunk.indexOf(10)) {
      const head = chunk.subarray(0, at);
      chunk = chunk.subarray(at + 1);
      if (!skipping && size + head.length <= MAX_LINE_BYTES) {
        yield Buffer.concat([...parts, head]).toString("utf8");
      } else if (!skipping) {
        yield null;
      }
      parts = [];
      size = 0;
      skipping = false;
    }
    size += chunk.length;
    if (skipping) continue;
    if (size > MAX_LINE_BYTES) {
      skipping = true;
      parts = [];
      yield null;
    } else {
      parts.push(chunk);
    }
  }
  if (!skipping && size > 0) yield Buffer.concat(parts).toString("utf8");
}

function failure(id: unknown, code: number, message: string): string {
  return JSON.stringify({ jsonrpc: "2.0", id, error: { code, message } });
}

/** The messages in a JSON or server-sent-events answer. */
function messages(body: string, contentType: string): Message[] {
  if (body.trim() === "") return [];
  if (!contentType.includes("text/event-stream")) return [JSON.parse(body)].flat();
  return body
    .split(/\r?\n\r?\n/)
    .map((event) =>
      event
        .split(/\r?\n/)
        .filter((line) => line.startsWith("data:"))
        .map((line) => line.slice(5).trimStart())
        .join("\n")
    )
    .filter((data) => data !== "")
    .map((data) => JSON.parse(data));
}

async function forward(request: Message, fetch: Fetch, session: Session): Promise<string[]> {
  const expectsAnswer = request.id !== undefined && typeof request.method === "string";
  try {
    const headers = new Headers({
      "content-type": "application/json",
      accept: "application/json, text/event-stream",
    });
    if (session.id) headers.set("mcp-session-id", session.id);
    if (session.protocolVersion && request.method !== "initialize") {
      headers.set("mcp-protocol-version", session.protocolVersion);
    }
    const response = await fetch(new Request(ENDPOINT, { method: "POST", headers, body: JSON.stringify(request) }));
    session.id = response.headers.get("mcp-session-id") ?? session.id;
    const answers = messages(await response.text(), response.headers.get("content-type") ?? "");
    if (request.method === "initialize") {
      const version = answers[0]?.result?.protocolVersion;
      if (typeof version === "string") session.protocolVersion = version;
    }
    if (answers.length === 0 && expectsAnswer) {
      return [failure(request.id, -32603, "The request was not answered")];
    }
    return answers.map((answer) => JSON.stringify(answer));
  } catch (error) {
    console.error("request failed:", error instanceof Error ? error.message : String(error));
    return expectsAnswer ? [failure(request.id, -32603, "Internal error")] : [];
  }
}

/** Runs until stdin ends, then waits for the requests still in progress. */
export async function runStdio(input: AsyncIterable<Buffer>, output: Output, fetch: Fetch): Promise<void> {
  const session: Session = {};
  const running = new Set<Promise<void>>();
  let written: Promise<void> = Promise.resolve();
  const write = (line: string) => {
    written = written.then(
      () => new Promise<void>((resolve, reject) => output.write(`${line}\n`, (e) => (e ? reject(e) : resolve())))
    );
    return written;
  };

  for await (const line of lines(input)) {
    if (line === null) {
      await write(failure(null, -32600, "The message is larger than 1 MB"));
      continue;
    }
    if (line.trim() === "") continue;
    let request: Message;
    try {
      request = JSON.parse(line);
      if (typeof request !== "object" || request === null || Array.isArray(request)) throw new Error("not an object");
    } catch {
      await write(failure(null, -32700, "Parse error"));
      continue;
    }
    const task = forward(request, fetch, session).then(async (answers) => {
      for (const answer of answers) await write(answer);
    });
    // Later requests depend on what initialize negotiates.
    if (request.method === "initialize") {
      await task;
    } else {
      running.add(task);
      void task.finally(() => running.delete(task));
    }
  }
  await Promise.all(running);
}
