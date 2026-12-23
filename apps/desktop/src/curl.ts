import type { Draft } from "./api";

export interface FromCurl {
  draft: Draft;
  /** Options that a request here cannot have. */
  left: string[];
  /** The body comes from a file. */
  file: boolean;
}

/** Take a command apart the way a shell does. It is never run. */
export function words(text: string): string[] | null {
  const found: string[] = [];
  let word: string | null = null;
  let i = 0;
  const escapes: Record<string, string> = { n: "\n", r: "\r", t: "\t", "\\": "\\", "'": "'", '"': '"' };
  while (i < text.length) {
    const char = text[i]!;
    // A line that goes on, in bash, cmd or PowerShell.
    const end = /^[\\^`]\r?\n/.exec(text.slice(i, i + 3));
    if (end) {
      i += end[0].length;
    } else if (/\s/.test(char)) {
      if (word !== null) found.push(word);
      word = null;
      i++;
    } else if (char === "$" && text[i + 1] === "'") {
      word ??= "";
      i += 2;
      const bytes: number[] = [];
      const add = (part: string) => bytes.push(...new TextEncoder().encode(part));
      while (text[i] !== "'") {
        if (i >= text.length) return null;
        if (text[i] !== "\\") {
          const point = String.fromCodePoint(text.codePointAt(i)!);
          add(point);
          i += point.length;
          continue;
        }
        const code = /^\\(?:x([0-9a-f]{1,2})|u([0-9a-f]{1,4})|([0-7]{1,3}))/i.exec(text.slice(i, i + 6));
        if (code) {
          if (code[1]) bytes.push(parseInt(code[1], 16));
          else if (code[2]) add(String.fromCharCode(parseInt(code[2], 16)));
          else bytes.push(parseInt(code[3]!, 8) & 255);
          i += code[0].length;
        } else {
          add(escapes[text[i + 1]!] ?? `\\${text[i + 1] ?? ""}`);
          i += 2;
        }
      }
      word += new TextDecoder().decode(new Uint8Array(bytes));
      i++;
    } else if (char === "'") {
      const close = text.indexOf("'", i + 1);
      if (close < 0) return null;
      word = (word ?? "") + text.slice(i + 1, close);
      i = close + 1;
    } else if (char === '"') {
      word ??= "";
      i++;
      while (text[i] !== '"') {
        if (i >= text.length) return null;
        if (text[i] === "\\" && /["\\$`\n]/.test(text[i + 1] ?? "")) {
          if (text[i + 1] !== "\n") word += text[i + 1];
          i += 2;
        } else {
          word += text[i++];
        }
      }
      i++;
    } else if (char === "\\" && i + 1 < text.length) {
      word = (word ?? "") + text[i + 1];
      i += 2;
    } else {
      word = (word ?? "") + char;
      i++;
    }
  }
  if (word !== null) found.push(word);
  return found;
}

const SHORT: Record<string, string> = {
  X: "request", H: "header", d: "data", u: "user", b: "cookie", A: "user-agent", e: "referer",
  G: "get", I: "head", F: "form", x: "proxy", E: "cert", o: "output", m: "max-time", T: "upload-file",
  s: "silent", S: "show-error", L: "location", k: "insecure", i: "include", v: "verbose", f: "fail",
  g: "globoff", N: "no-buffer", O: "remote-name", j: "junk-session-cookies", c: "cookie-jar", w: "write-out",
};
const WITH_VALUE = new Set([
  "request", "header", "data", "data-raw", "data-binary", "data-ascii", "data-urlencode", "json",
  "user", "cookie", "user-agent", "referer", "url", "form", "form-string", "proxy", "cert", "key",
  "cacert", "output", "max-time", "connect-timeout", "upload-file", "cookie-jar", "write-out",
  "resolve", "retry", "oauth2-bearer", "url-query", "proxy-user", "proxy-header", "cert-type",
]);
/** They change nothing about the request itself. */
const HARMLESS = new Set([
  "silent", "show-error", "location", "include", "verbose", "fail", "globoff", "no-buffer",
  "compressed", "output", "remote-name", "max-time", "connect-timeout", "write-out", "retry",
  "http2", "http1.0", "progress-bar", "no-progress-meter",
]);

const base64 = (text: string) =>
  btoa(String.fromCharCode(...new TextEncoder().encode(text)));

/** `null` if this is not a cURL command that can be read. */
export function parseCurl(text: string): FromCurl | null {
  if (!/^\s*(\$\s+)?curl(\.exe)?\s/i.test(text)) return null;
  const all = words(text.trim());
  if (!all) return null;
  const args = all.slice(all.findIndex((word) => /^curl(\.exe)?$/i.test(word)) + 1);
  const headers: [string, string][] = [];
  const data: string[] = [];
  const left = new Set<string>();
  let [url, method, file, http1Only, get] = [null as string | null, null as string | null, false, false, false];
  const header = (name: string, value: string) => {
    if (!headers.some(([known]) => known.toLowerCase() === name.toLowerCase())) headers.push([name, value]);
  };
  const later: (() => void)[] = [];

  const option = (name: string, value: string, written: string) => {
    switch (name) {
      case "request":
        method = value.toUpperCase();
        break;
      case "header": {
        const [, key, rest] = /^([^:;]+)[:;]\s*(.*)$/s.exec(value) ?? [];
        if (key !== undefined && rest !== undefined && (rest !== "" || value.endsWith(";"))) {
          headers.push([key.trim(), rest.trim()]);
        }
        break;
      }
      case "data":
      case "data-ascii":
      case "data-binary":
      case "json":
        if (value.startsWith("@")) file = true;
        else data.push(name === "data" || name === "data-ascii" ? value.replace(/[\r\n]+/g, "") : value);
        if (name === "json") {
          later.push(() => header("Content-Type", "application/json"));
          later.push(() => header("Accept", "application/json"));
        }
        break;
      case "data-raw":
        data.push(value);
        break;
      case "data-urlencode": {
        const [, key, rest] = /^([^=@]*)=(.*)$/s.exec(value) ?? [];
        if (rest !== undefined) data.push((key ? `${key}=` : "") + encodeURIComponent(rest));
        else if (value.includes("@")) file = true;
        else data.push(encodeURIComponent(value));
        break;
      }
      case "user":
        later.push(() => header("Authorization", `Basic ${base64(value)}`));
        break;
      case "oauth2-bearer":
        later.push(() => header("Authorization", `Bearer ${value}`));
        break;
      case "cookie":
        if (value.includes("=")) headers.push(["Cookie", value]);
        else left.add(written);
        break;
      case "user-agent":
        headers.push(["User-Agent", value]);
        break;
      case "referer":
        headers.push(["Referer", value]);
        break;
      case "url":
        url ??= value;
        break;
      case "get":
        get = true;
        break;
      case "head":
        method ??= "HEAD";
        break;
      case "http1.1":
        http1Only = true;
        break;
      default:
        if (!HARMLESS.has(name)) left.add(written);
    }
  };

  for (let i = 0; i < args.length; i++) {
    const arg = args[i]!;
    // Another command begins.
    if (arg === "|" || arg === "&&" || arg === ";" || arg === ">") break;
    if (arg.startsWith("--") && arg.length > 2) {
      const name = arg.slice(2);
      option(name, WITH_VALUE.has(name) ? (args[++i] ?? "") : "", arg);
    } else if (arg.startsWith("-") && arg.length > 1) {
      for (let at = 1; at < arg.length; at++) {
        const name = SHORT[arg[at]!] ?? arg[at]!;
        if (WITH_VALUE.has(name)) {
          option(name, arg.slice(at + 1) || (args[++i] ?? ""), `-${arg[at]}`);
          break;
        }
        option(name, "", `-${arg[at]}`);
      }
    } else {
      url ??= arg;
    }
  }
  if (!url) return null;
  for (const add of later) add();
  let address: string = /^[a-z][a-z0-9+.-]*:\/\//i.test(url) ? url : `http://${url}`;
  let body = data.join("&");
  if (get && body) {
    address += (address.includes("?") ? "&" : "?") + body;
    body = "";
  } else if (data.length > 0) {
    header("Content-Type", "application/x-www-form-urlencoded");
  }
  const usual = body || file ? "POST" : "GET";
  return {
    draft: { method: method ?? usual, url: address, headers, body, http1Only },
    left: [...left],
    file,
  };
}

/** What was pasted, if a request can be made of it. */
export function fromPaste(text: string): FromCurl | null {
  const plain = text.trim();
  if (/^https?:\/\/[^\s/]+\S*$/i.test(plain)) {
    return {
      draft: { method: "GET", url: plain, headers: [["Accept", "*/*"]], body: "", http1Only: false },
      left: [],
      file: false,
    };
  }
  return parseCurl(plain);
}
