# Changelog

## 0.1.0 (2026-12-22)

- Send a request again, edit it first, or write a new one. Copy it as a cURL command.
- Save and open sessions and HAR files, with tokens, cookies and passwords hidden by default.
- AI access: a local MCP server that finds requests, reads them, waits for them and explains
  failures. It is off by default and shows only the hosts you choose.
- Apps that refuse the certificate keep working: after several refusals their connections to that
  host are no longer decrypted.
- Installers for Windows, macOS and Linux.

## 0.1.0-alpha.1 (2026-12-22)

The first version with a window. There are no installers yet.

- Desktop app: a live list of requests with filters, headers, content and WebSocket messages.
- Shows the app behind each request and the time of each phase.
- Installs and removes the root certificate, and sets and restores the system proxy.
- Hosts can be left out of decryption.
- Proxy engine: intercepts HTTPS, HTTP/1.1, HTTP/2 and WebSocket traffic.
