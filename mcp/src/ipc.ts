/** One request per connection to the app's local socket or named pipe. */
import { readFile } from "node:fs/promises";
import { createConnection } from "node:net";
import { homedir } from "node:os";
import { join } from "node:path";

const ENDPOINT_FILE = "mcp-ipc.json";
const PROTOCOL_VERSION = 1;
const MAX_RESPONSE_BYTES = 1024 * 1024 + 1;
// A little longer than the deadline of the app, so that its answer arrives first.
const TIMEOUT_MS = 35_000;

export interface IpcFailure {
  code: string;
  message: string;
}

export type IpcResult = { ok: true; result: unknown } | { ok: false; error: IpcFailure };

const NOT_RUNNING: IpcFailure = {
  code: "APP_NOT_RUNNING",
  message: "Outlook Desktop is not running, or MCP access is turned off in its settings.",
};

const BROKEN: IpcFailure = {
  code: "INTERNAL",
  message: "Outlook Desktop did not send a usable answer.",
};

/** `--data-dir`, then `OUTLOOK_MCP_DATA_DIR`, then where the app keeps its database. */
export function dataDirFrom(args: string[], env: NodeJS.ProcessEnv, platform: NodeJS.Platform): string {
  const flag = args.indexOf("--data-dir");
  const chosen = (flag >= 0 ? args[flag + 1] : undefined) || env.OUTLOOK_MCP_DATA_DIR;
  if (chosen) return chosen;
  if (platform === "win32") return join(env.LOCALAPPDATA || env.USERPROFILE || ".", "OutlookDesktop");
  return join(env.HOME || homedir(), "Library", "Application Support", "OutlookDesktop");
}

export async function callApp(dataDir: string, method: string, params: unknown): Promise<IpcResult> {
  // Read on every call: the app writes a new token each time it starts.
  let endpoint: { address?: unknown; token?: unknown };
  try {
    endpoint = JSON.parse(await readFile(join(dataDir, ENDPOINT_FILE), "utf8"));
  } catch {
    return { ok: false, error: NOT_RUNNING };
  }
  const { address, token } = endpoint;
  if (typeof address !== "string" || typeof token !== "string") return { ok: false, error: NOT_RUNNING };
  const line = `${JSON.stringify({ v: PROTOCOL_VERSION, token, id: "1", method, params })}\n`;
  return exchange(address, line);
}

function exchange(address: string, line: string): Promise<IpcResult> {
  return new Promise((resolve) => {
    const chunks: Buffer[] = [];
    let size = 0;
    let connected = false;
    const socket = createConnection({ path: address });
    const finish = (result: IpcResult) => {
      clearTimeout(timer);
      socket.destroy();
      resolve(result);
    };
    const timer = setTimeout(
      () => finish({ ok: false, error: { code: "TIMEOUT", message: "Outlook Desktop did not answer in time." } }),
      TIMEOUT_MS
    );
    const answer = () => {
      try {
        const reply = JSON.parse(Buffer.concat(chunks).toString("utf8"));
        if (reply.error) {
          finish({ ok: false, error: { code: String(reply.error.code), message: String(reply.error.message) } });
        } else {
          finish({ ok: true, result: reply.result });
        }
      } catch {
        finish({ ok: false, error: BROKEN });
      }
    };
    socket.on("connect", () => {
      connected = true;
      socket.write(line);
    });
    socket.on("data", (chunk: Buffer) => {
      size += chunk.length;
      if (size > MAX_RESPONSE_BYTES) return finish({ ok: false, error: BROKEN });
      chunks.push(chunk);
      // The answer is one line; a named pipe may report no clean end after it.
      if (chunk.includes(10)) answer();
    });
    socket.on("end", answer);
    // The error text can contain the socket path, so it is not passed on.
    socket.on("error", () => finish({ ok: false, error: connected ? BROKEN : NOT_RUNNING }));
  });
}
