import type { Copied, CopyFormat } from "./api";

const NAMES: Record<CopyFormat | "table", [one: string, many: string]> = {
  url: ["the URL", "URLs"],
  curl: ["the cURL command", "cURL commands"],
  curlPowerShell: ["the cURL command", "cURL commands"],
  requestHeaders: ["the request headers", "sets of request headers"],
  responseHeaders: ["the response headers", "sets of response headers"],
  requestBody: ["the request body", "request bodies"],
  responseBody: ["the response body", "response bodies"],
  har: ["the request as HAR", "requests as HAR"],
  table: ["the row", "rows"],
};

/** What to tell after copying. `hidden` says that secrets were left out. */
export function said(
  format: CopyFormat | "table",
  { copied, skipped, hasSecrets }: Copied,
  hidden: boolean,
): string {
  const [one, many] = NAMES[format];
  const parts = [`Copied ${copied === 1 ? one : `${copied} ${many}`}.`];
  if (skipped > 0) parts.push(`${skipped} had nothing to copy.`);
  if (hasSecrets && hidden) parts.push("Cookies and tokens are hidden.");
  else if (hasSecrets) parts.push(`${copied === 1 ? "It contains" : "They contain"} cookies or tokens.`);
  return parts.join(" ");
}

export const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
