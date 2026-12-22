// Preloaded into the sidecar by the tests: records every attempt to leave the
// machine. A connection to a local socket path is the only kind allowed.
import dns from "node:dns";
import { appendFileSync } from "node:fs";
import net from "node:net";

const record = (what) => appendFileSync(process.env.OUTLOOK_MCP_TEST_LOG, `${what}\n`);

const realConnect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (...args) {
  const first = Array.isArray(args[0]) ? args[0][0] : args[0];
  const path = typeof first === "string" ? first : first?.path;
  if (typeof path !== "string") record(`connect ${JSON.stringify(first)}`);
  return realConnect.apply(this, args);
};
const realListen = net.Server.prototype.listen;
net.Server.prototype.listen = function (...args) {
  record("listen");
  return realListen.apply(this, args);
};
const realLookup = dns.lookup;
dns.lookup = (host, ...args) => {
  record(`lookup ${host}`);
  return realLookup(host, ...args);
};
globalThis.fetch = async (input) => {
  record(`fetch ${input instanceof Request ? input.url : input}`);
  throw new Error("network is not allowed");
};
