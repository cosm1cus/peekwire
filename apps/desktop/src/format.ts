export function size(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  const units = ["kB", "MB", "GB"];
  let value = bytes;
  let unit = "";
  for (unit of units) {
    value /= 1000;
    if (value < 999.5) break;
  }
  return `${value < 9.95 ? value.toFixed(1) : Math.round(value)} ${unit}`;
}

export function duration(ms: number): string {
  if (ms < 1) return "<1 ms";
  if (ms < 999.5) return `${Math.round(ms)} ms`;
  if (ms < 59_950) return `${(ms / 1000).toFixed(1)} s`;
  const seconds = Math.round(ms / 1000);
  return `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
}

export function time(ms: number): string {
  const date = new Date(ms);
  const pad = (n: number, width = 2) => String(n).padStart(width, "0");
  return (
    `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}` +
    `.${pad(date.getMilliseconds(), 3)}`
  );
}

/** Room for the spaces in front of the lines. A string cannot hold much more. */
const MAX_INDENT = 200_000_000;

/** The place after a string that begins at `start`, or -1 if it does not end. */
function stringEnd(text: string, start: number): number {
  for (let i = start + 1; i < text.length; i++) {
    const char = text[i];
    if (char === '"') return i + 1;
    if (char === "\\") i++;
  }
  return -1;
}

/**
 * Indent JSON without parsing it. Parsing would change what is shown: long
 * numbers lose digits and repeated keys disappear. Returns `null` if the text
 * is not JSON, or nested so deeply that it would grow without measure.
 */
export function prettyJson(text: string): string | null {
  // A pattern for whole strings would run out of stack in a very long one.
  const token = /\s*(?:([{}[\],:])|(")|([^\s{}[\],:"]+))/y;
  const end = text.trimEnd().length;
  const stack: string[] = [];
  const out: string[] = [];
  let previous = "";
  let position = 0;
  let indent = 0;
  const line = () => {
    indent += 2 * stack.length;
    out.push("\n", "  ".repeat(stack.length));
  };
  while (position < end) {
    if (indent > MAX_INDENT) return null;
    token.lastIndex = position;
    const match = token.exec(text);
    if (!match) return null;
    position = token.lastIndex;
    const [, mark, quote, word] = match;
    if (quote !== undefined || word !== undefined) {
      if (word !== undefined && !/^(true|false|null|-?\d[\d.eE+-]*)$/.test(word)) return null;
      if (previous === "value" || previous === "}" || previous === "]") return null;
      if (previous === "{" || previous === "[") line();
      if (word !== undefined) {
        out.push(word);
      } else {
        const start = position - 1;
        position = stringEnd(text, start);
        if (position < 0) return null;
        out.push(text.slice(start, position));
      }
      previous = "value";
      continue;
    }
    switch (mark) {
      case "{":
      case "[":
        if (previous === "value" || previous === "}" || previous === "]") return null;
        if (previous === "{" || previous === "[") line();
        out.push(mark);
        stack.push(mark);
        break;
      case "}":
      case "]": {
        const open = stack.pop();
        if (open !== (mark === "}" ? "{" : "[")) return null;
        if (previous === "," || previous === ":") return null;
        if (previous !== open) line();
        out.push(mark);
        break;
      }
      case ",":
        if (stack.length === 0 || /^[[{,:]$/.test(previous)) return null;
        out.push(",");
        line();
        break;
      default:
        if (previous !== "value" || stack.at(-1) !== "{") return null;
        out.push(": ");
    }
    previous = mark ?? "";
  }
  return stack.length === 0 && previous !== "" ? out.join("") : null;
}

/** Whether the bytes look like text in UTF-8. Judged by the start. */
export function isText(data: Uint8Array): boolean {
  const start = data.subarray(0, 4096);
  if (start.includes(0)) return false;
  // The end of the sample may split a character.
  const decoded = new TextDecoder().decode(start, { stream: true });
  let strange = 0;
  for (const char of decoded) {
    if (char === "\ufffd" || (char < " " && !"\t\n\r\f\x1b".includes(char))) strange++;
  }
  return strange <= decoded.length / 100;
}

export function hexLine(data: Uint8Array, line: number): { offset: string; hex: string; text: string } {
  const start = line * 16;
  const bytes = Array.from(data.subarray(start, start + 16));
  const hex = bytes.map((b) => b.toString(16).padStart(2, "0"));
  return {
    offset: start.toString(16).padStart(8, "0"),
    hex: `${hex.slice(0, 8).join(" ").padEnd(23)}  ${hex.slice(8).join(" ").padEnd(23)}`,
    text: bytes.map((b) => (b >= 32 && b < 127 ? String.fromCharCode(b) : "·")).join(""),
  };
}

/**
 * An edited text with the line breaks it had. A text box makes \n of every
 * \r\n, but a form with several parts cannot be read without them. New lines
 * end like those of `original`.
 */
export function keepBreaks(edited: string, before: string, original: string): string {
  let [start, same] = [0, 0];
  while (start < before.length && same < edited.length) {
    const isBreak = before[start] === "\r";
    if (edited[same] !== (isBreak ? "\n" : before[start])) break;
    start += isBreak && before[start + 1] === "\n" ? 2 : 1;
    same++;
  }
  let [end, last] = [before.length, edited.length];
  while (end > start && last > same) {
    const isPair = before[end - 1] === "\n" && before[end - 2] === "\r";
    if (edited[last - 1] !== (before[end - 1] === "\r" ? "\n" : before[end - 1])) break;
    end -= isPair ? 2 : 1;
    last--;
  }
  const changed = edited.slice(same, last);
  return (
    before.slice(0, start) +
    (original.includes("\r\n") ? changed.replace(/\n/g, "\r\n") : changed) +
    before.slice(end)
  );
}

/** One header per line. */
export const formatHeaders = (headers: [string, string][]) =>
  headers.map(([name, value]) => `${name}: ${value}`).join("\n");

/** `wrong` is the first line that is not a header, counted from 1. */
export function parseHeaders(text: string): {
  headers: [string, string][];
  wrong: number | null;
} {
  const headers: [string, string][] = [];
  let wrong: number | null = null;
  text.split(/\r?\n/).forEach((line, index) => {
    if (line.trim() === "") return;
    // Names of HTTP/2 can begin with a colon, but nobody can set those.
    const [, name, value] = /^([^\s:]+)\s*:\s*(.*?)\s*$/.exec(line) ?? [];
    if (name === undefined || value === undefined) wrong ??= index + 1;
    else headers.push([name, value]);
  });
  return { headers, wrong };
}
