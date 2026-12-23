// Writes the licenses of everything by others inside PeekWire to
// target/THIRD-PARTY-NOTICES.html, which goes into each download.
//
//   npm --prefix apps/desktop ci
//   node scripts/notices.mjs
//
// Needs cargo-about: cargo install cargo-about --features cli
import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const run = (command, args, options = {}) =>
  execFileSync(command, args, { cwd: root, encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "inherit"], ...options });
const escape = (text) => text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
/** The license files in a folder, one after the other. */
const texts = (folder) => {
  const files = readdirSync(folder).filter((name) => /^(licen[sc]e|copying|notice)/i.test(name));
  if (!files.length) throw new Error(`no license in ${folder}`);
  return escape(files.map((name) => readFileSync(join(folder, name), "utf8").trim()).join("\n\n"));
};
const entry = (name, folder) => `<h3>${escape(name)}</h3>\n<pre>${texts(folder)}</pre>\n`;

const crates = run("cargo", ["about", "generate", "--locked", "--fail", "--workspace", "-c", "scripts/about.toml", "scripts/about.hbs"]);

// The window.
const packages = run("npm", ["ls", "--omit=dev", "--all", "--parseable"], {
  cwd: join(root, "apps/desktop"),
  shell: process.platform === "win32",
});
const window = [...new Set(packages.trim().split(/\r?\n/).slice(1))].map((folder) => {
  const { name, version } = JSON.parse(readFileSync(join(folder, "package.json"), "utf8"));
  return [`${name} ${version}`, folder];
}).sort(([a], [b]) => (a < b ? -1 : 1)).map((one) => entry(...one));

// Programs in C that crates bring along.
const { packages: all } = JSON.parse(run("cargo", ["metadata", "--format-version", "1", "--locked"]));
const quickjs = dirname(all.find(({ name }) => name === "rquickjs-sys").manifest_path);

const page = `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>PeekWire: licenses of others</title>
<style>
  body { font: 14px/1.5 "Segoe UI", system-ui, sans-serif; max-width: 960px; margin: 2em auto; padding: 0 1em; color: #1b1f24; background: #fff; }
  pre { white-space: pre-wrap; background: #f4f5f7; padding: 1em; border-radius: 6px; font-size: 12px; }
</style>
</head>
<body>
<h1>Licenses of others</h1>
<p>PeekWire is under the MIT or the Apache 2.0 license, at your option. It contains the work of others,
under the licenses below. The source of PeekWire is at
<a href="https://github.com/cosm1cus/peekwire">github.com/cosm1cus/peekwire</a>.</p>
<p>It also contains the standard library of <a href="https://github.com/rust-lang/rust">Rust</a> (MIT or
Apache 2.0) and, on Windows, the loader of
<a href="https://www.nuget.org/packages/Microsoft.Web.WebView2">WebView2</a> by Microsoft.</p>
<p>The small program for the Android emulator contains the
<a href="https://sourceware.org/glibc/">GNU C Library</a> under the
<a href="https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html">LGPL 2.1</a>. To build it with another
version of that library, use <code>scripts/android-relay.mjs</code> in the source.</p>
<pre>${escape(readFileSync(join(root, "crates/android-relay/LICENSE-glibc.txt"), "utf8"))}</pre>
<h2>Wintun (only on Windows)</h2>
<pre>${texts(join(root, "crates/capture/wintun"))}</pre>
<h2>QuickJS</h2>
<pre>${texts(join(quickjs, "quickjs"))}</pre>
<h2>The window</h2>
${window.join("")}
${crates}
</body>
</html>
`;
const out = join(root, "target", "THIRD-PARTY-NOTICES.html");
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, page);
console.log(`${out}: ${window.length} packages of the window, ${(page.match(/<li>/g) ?? []).length} crates`);
