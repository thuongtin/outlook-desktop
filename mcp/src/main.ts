/**
 * `outlook-mcp`: MCP over stdio, answered by the running Outlook Desktop app.
 *
 * stdout carries JSON-RPC only. Both lines below must run before mcp-use is
 * loaded: it logs to stdout and reports anonymous usage unless told otherwise.
 */
import { format } from "node:util";

(globalThis as { __MCP_USE_ANONYMIZED_TELEMETRY__?: boolean }).__MCP_USE_ANONYMIZED_TELEMETRY__ = false;
for (const level of ["log", "info", "debug", "warn", "error", "trace"] as const) {
  console[level] = (...args: unknown[]) => {
    process.stderr.write(`${format(...args)}\n`);
  };
}

async function main(): Promise<void> {
  const { dataDirFrom } = await import("./ipc");
  const { createServer } = await import("./tools");
  const { runStdio } = await import("./stdio");
  const server = createServer(dataDirFrom(process.argv.slice(2), process.env, process.platform));
  await runStdio(process.stdin, process.stdout, (request) => server.fetch(request));
}

main().then(
  () => process.exit(0),
  (error: unknown) => {
    console.error("outlook-mcp stopped:", error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
);
