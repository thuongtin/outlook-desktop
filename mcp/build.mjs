// Bundles the sidecar into dist/outlook-mcp.mjs; `--compile` also turns the
// bundle into a single executable with Bun.
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { notices } from "./notices.mjs";

const BUN_VERSION = "1.3.9";
const here = (path) => fileURLToPath(new URL(path, import.meta.url));
const bundle = here("./dist/outlook-mcp.mjs");
const stub = here("./src/stub.ts");

const { metafile } = await build({
  metafile: true,
  entryPoints: [here("./src/main.ts")],
  outfile: bundle,
  bundle: true,
  platform: "node",
  format: "esm",
  target: "node22",
  legalComments: "eof",
  alias: { "@mcp-use/client": stub },
  define: { "process.env.NODE_ENV": '"production"' },
  // Lets bundled CommonJS modules require Node built-ins.
  banner: { js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);' },
  logLevel: "warning",
});
writeFileSync(here("./dist/THIRD_PARTY_NOTICES.txt"), notices(Object.keys(metafile.inputs)));

const args = process.argv.slice(2);
if (args.includes("--compile")) {
  const bun = process.env.BUN || "bun";
  const version = execFileSync(bun, ["--version"], { encoding: "utf8" }).trim();
  if (version !== BUN_VERSION) throw new Error(`Bun ${BUN_VERSION} is required, found ${version}`);
  const option = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
  const target = option("--target");
  execFileSync(
    bun,
    [
      "build",
      "--compile",
      // Without these the executable would read .env and bunfig.toml from the folder it is started in.
      "--no-compile-autoload-dotenv",
      "--no-compile-autoload-bunfig",
      ...(target ? [`--target=${target}`] : []),
      bundle,
      "--outfile",
      option("--outfile") ?? here("./dist/outlook-mcp"),
    ],
    { stdio: "inherit" }
  );
}
