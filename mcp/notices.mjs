// License notices for everything that ends up inside the sidecar executable.
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

// Packages inside the bundle. The build fails when another one shows up.
const PACKAGES = ["@mcp-use/cli", "@modelcontextprotocol/core", "@modelcontextprotocol/server", "jose", "mcp-use", "zod"];

const MIT = `Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.`;

const BUN = `The executable embeds the Bun runtime (MIT), which statically links other libraries, among them
JavaScriptCore (LGPL-2). Their licenses and the way to relink are described at
https://github.com/oven-sh/bun/blob/bun-v1.3.9/LICENSE.md`;

export function notices(inputs) {
  const bundled = new Set(
    inputs.flatMap((path) => {
      const match = path.match(/.*node_modules\/((?:@[^/]+\/)?[^/]+)\//);
      return match ? [match[1]] : [];
    })
  );
  const unknown = [...bundled].filter((name) => !PACKAGES.includes(name));
  if (unknown.length) throw new Error(`Add license notices for: ${unknown.join(", ")}`);

  const sections = [`## Bun\n\n${BUN}`];
  for (const name of PACKAGES) {
    const dir = fileURLToPath(new URL(`./node_modules/${name}/`, import.meta.url));
    const { version, license, author } = JSON.parse(readFileSync(`${dir}package.json`, "utf8"));
    const files = readdirSync(dir).filter((file) => /^(licen[cs]e|notice|third_party_notices)/i.test(file));
    const text = files.length
      ? files.map((file) => readFileSync(`${dir}${file}`, "utf8").trim()).join("\n\n")
      : `Copyright (c) ${author?.name ?? author}\n\n${MIT}`;
    sections.push(`## ${name} ${version} (${license})\n\n${text}`);
  }
  return `# Third-party notices\n\n${sections.join("\n\n")}\n`;
}
