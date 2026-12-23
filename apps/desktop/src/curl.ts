import type { Draft } from "./api";

export interface FromCurl {
  draft: Draft;
  /** Options that a request here cannot have, and other commands. */
  left: string[];
  /** The body comes from a file. */
  file: boolean;
}

/** An option on a line of its own belongs to the command, even without a sign that the line goes on. */
const OPTION = /--?[a-z]/iy;
/** Inside of a word, these are more likely a part of an address without quotes. */
const OPERATOR = /[;&|](?=[;&|\s]|$|curl(\.exe)?\s)/iy;
const LINE_END = /\r?\n/y;
const isAt = (pattern: RegExp, text: string, at: number) => {
  pattern.lastIndex = at;
  return pattern.test(text);
};

/** The words of the first command. */
export const words = (text: string) => split(text)?.words ?? null;

/** Take the first command apart the way a shell does. It is never run. */
function split(text: string): { words: string[]; rest: string } | null {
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
      let isNewLine = false;
      for (; i < text.length && /\s/.test(text[i]!); i++) isNewLine ||= text[i] === "\n";
      if (isNewLine && found.length > 1 && !isAt(OPTION, text, i)) break;
    } else if (word === null ? /[;&|]/.test(char) : isAt(OPERATOR, text, i)) {
      break;
    } else if (word === null && text.startsWith('^"', i)) {
      // The way browsers write for cmd, which takes any character after ^ as it is.
      word = "";
      i += 2;
      const next = () => {
        if (text[i] === "^") {
          i++;
          if (isAt(LINE_END, text, i)) i = LINE_END.lastIndex;
          // The clipboard of Windows adds the \r.
          if (isAt(LINE_END, text, i)) i = LINE_END.lastIndex - 1;
        }
        return text[i++];
      };
      for (let part = next(); part !== '"'; part = next()) {
        if (part === "\\") {
          part = next();
          if (part !== '"' && part !== "\\") word += "\\";
        }
        if (part === undefined) return null;
        word += part;
      }
    } else if (char === "^" && /[&|<>]/.test(text[i + 1] ?? "")) {
      word = (word ?? "") + text[i + 1];
      i += 2;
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
  return { words: found, rest: text.slice(i) };
}

const SHORT: Record<string, string> = {
  X: "request", H: "header", d: "data", u: "user", b: "cookie", A: "user-agent", e: "referer",
  G: "get", I: "head", F: "form", x: "proxy", E: "cert", o: "output", m: "max-time", T: "upload-file",
  s: "silent", S: "show-error", L: "location", k: "insecure", i: "include", v: "verbose", f: "fail",
  g: "globoff", N: "no-buffer", O: "remote-name", j: "junk-session-cookies", c: "cookie-jar", w: "write-out",
  C: "continue-at", D: "dump-header", K: "config", P: "ftp-port", Q: "quote", r: "range", t: "telnet-option",
  U: "proxy-user", y: "speed-time", Y: "speed-limit", z: "time-cond",
};
const WITH_VALUE = new Set([
  "abstract-unix-socket", "alt-svc", "aws-sigv4", "cacert", "capath", "cert", "cert-type", "ciphers",
  "config", "connect-timeout", "connect-to", "continue-at", "cookie", "cookie-jar", "create-file-mode",
  "crlfile", "curves", "data", "data-ascii", "data-binary", "data-raw", "data-urlencode", "delegation",
  "dns-interface", "dns-ipv4-addr", "dns-ipv6-addr", "dns-servers", "doh-url", "dump-header", "ech",
  "egd-file", "engine", "etag-compare", "etag-save", "expect100-timeout", "form", "form-string",
  "ftp-account", "ftp-alternative-to-user", "ftp-method", "ftp-port", "ftp-ssl-ccc-mode",
  "happy-eyeballs-timeout-ms", "haproxy-clientip", "header", "hostpubmd5", "hostpubsha256", "hsts",
  "interface", "ip-tos", "ipfs-gateway", "json", "keepalive-cnt", "keepalive-time", "key", "key-type",
  "knownhosts", "krb", "libcurl", "limit-rate", "local-port", "login-options", "mail-auth", "mail-from",
  "mail-rcpt", "max-filesize", "max-redirs", "max-time", "netrc-file", "noproxy", "oauth2-bearer", "output",
  "output-dir", "parallel-max", "parallel-max-host", "pass", "pinnedpubkey", "preproxy", "proto",
  "proto-default", "proto-redir", "proxy", "proxy-cacert", "proxy-capath", "proxy-cert", "proxy-cert-type",
  "proxy-ciphers", "proxy-crlfile", "proxy-header", "proxy-key", "proxy-key-type", "proxy-pass",
  "proxy-pinnedpubkey", "proxy-service-name", "proxy-tls13-ciphers", "proxy-tlsauthtype",
  "proxy-tlspassword", "proxy-tlsuser", "proxy-user", "proxy1.0", "pubkey", "quote", "random-file", "range",
  "rate", "referer", "request", "request-target", "resolve", "retry", "retry-delay", "retry-max-time",
  "sasl-authzid", "service-name", "sigalgs", "socks4", "socks4a", "socks5", "socks5-gssapi-service",
  "socks5-hostname", "speed-limit", "speed-time", "ssl-sessions", "stderr", "telnet-option", "tftp-blksize",
  "time-cond", "tls-max", "tls13-ciphers", "tlsauthtype", "tlspassword", "tlsuser", "trace", "trace-ascii",
  "trace-config", "unix-socket", "upload-file", "upload-flags", "url", "url-query", "user", "user-agent",
  "variable", "vlan-priority", "write-out",
]);
/** They change nothing about the request itself. */
const HARMLESS = new Set([
  "silent", "show-error", "location", "include", "verbose", "fail", "globoff", "no-buffer",
  "compressed", "output", "remote-name", "max-time", "connect-timeout", "write-out", "retry",
  "http2", "http1.0", "progress-bar", "no-progress-meter",
]);

const WEB = /^https?:\/\//i;
const OTHERS = "the other commands";

const base64 = (text: string) =>
  btoa(String.fromCharCode(...new TextEncoder().encode(text)));

/** `null` if this is not a cURL command that can be read. */
export function parseCurl(text: string): FromCurl | null {
  if (!/^\s*(\$\s+)?curl(\.exe)?\s/i.test(text)) return null;
  const command = split(text.trim().replace(/^\$\s+/, ""));
  if (!command) return null;
  const args = command.words.slice(1);
  const headers: [string, string][] = [];
  const data: string[] = [];
  const left = new Set<string>();
  /** Headers that need no default, also because the command does not want them. */
  const known = new Set<string>();
  let [url, method, file, http1Only, get] = [null as string | null, null as string | null, false, false, false];
  const add = (name: string, value: string) => {
    known.add(name.toLowerCase());
    headers.push([name, value]);
  };
  const header = (name: string, value: string) => {
    if (!known.has(name.toLowerCase())) add(name, value);
  };
  const later: (() => void)[] = [];

  const option = (name: string, value: string, written: string) => {
    switch (name) {
      case "request":
        method = value.toUpperCase();
        break;
      case "header": {
        const [, key, rest] = /^([^:;]+)[:;]\s*(.*)$/s.exec(value) ?? [];
        if (key === undefined || rest === undefined) break;
        if (rest !== "" || value.endsWith(";")) add(key.trim(), rest.trim());
        else known.add(key.trim().toLowerCase());
        break;
      }
      case "data":
      case "data-ascii":
      case "data-binary":
      case "json":
        if (value.startsWith("@")) file = true;
        else data.push(value);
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
        if (value.includes("=")) add("Cookie", value);
        else left.add(written);
        break;
      case "user-agent":
        add("User-Agent", value);
        break;
      case "referer":
        add("Referer", value);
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
    if (arg === ">") break;
    if (arg === "--next" || arg === "-:") {
      left.add(OTHERS);
      break;
    }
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
      // The value of an unknown option looks like an address, too.
      if (url === null || (!WEB.test(url) && WEB.test(arg))) url = arg;
    }
  }
  if (!url) return null;
  // What belongs to another command must not get into this request.
  if (/(^|[\s;&|(])curl(\.exe)?\s/i.test(command.rest)) left.add(OTHERS);
  for (const work of later) work();
  let address: string = /^[a-z][a-z0-9+.-]*:\/\//i.test(url) ? url : `http://${url}`;
  let body = data.join("&");
  if (get) {
    if (body) address += (address.includes("?") ? "&" : "?") + body;
    body = "";
  } else if (data.length > 0) {
    header("Content-Type", "application/x-www-form-urlencoded");
  }
  const usual = !get && (data.length > 0 || file) ? "POST" : "GET";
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
