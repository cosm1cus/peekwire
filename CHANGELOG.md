# Changelog

## Unreleased

- New setting: after a power cut, put the old proxy settings back when you sign in, without opening
  PeekWire. Off unless you turn it on.

## 0.6.0 (2026-12-23)

The first public release.

- Running programs on Windows: choose programs that ignore a proxy, and PeekWire sees their traffic.
  Windows asks for permission each time. The other programs go on as before. New, and not yet tried
  together with a VPN or after the computer slept.
- Look at one app: only its requests and hosts are shown, and all other apps are left alone.
- Choose several requests, and copy them as addresses, cURL commands, headers, a table or HAR. Right-click
  a request, an app, a host or a header to see what can be done with it.
- Paste an address or a cURL command to make a request of it.
- Columns can be resized, fitted to their content, hidden and shown.
- AI access: tick apps and their hosts instead of typing addresses.
- Each download contains the licenses of the software by others that is inside.

Fixed:

- Requests failed with status 502 after a server had closed an idle connection.
- Requests that an app cancelled stayed in the list as if they were still running.
- After a power cut, the system proxy could stay on, or could not be turned on again.
- Settings that cannot be read are no longer replaced by the defaults, and PeekWire says why it cannot
  start.
- With one app chosen, `http://` requests of other apps are left alone, too. Hosts that are not to be
  decrypted stay so if an app connects to their IP address.
- Tokens and passwords are also hidden in XML, in GraphQL and in values inside other values.
- Rules work for addresses with `*` in the query or with letters beyond ASCII, and leave streams alone
  that have no end.
- Shortcuts work with Ukrainian and other keyboard layouts.
- cURL commands that Chrome copies for the Windows command prompt can be pasted.
- `curl` works in the terminal of PeekWire if your user name is not in Latin letters.
- Very long bodies, lists and JSON texts no longer empty or cut off the window.
- Java and .NET programs are listed by name on macOS and Linux.

## 0.5.0 (2026-12-23)

- Android emulator: PeekWire starts it, adds its certificate to those of the system and redirects
  all connections to itself, so you see the traffic of apps made by others, even of those that
  ignore a proxy. Each app is listed by its name. Also installs `.apk` files and archives of them
  (`.apks`, `.xapk`, `.apkm`). Needs the Android SDK. On a Mac with Apple silicon, it only sets a
  proxy. Apps that open only if Google Play installed them do not work.

## 0.4.0 (2026-12-23)

- `peekwire-cli`: PeekWire without a window. Runs a command with the same rules as in the window,
  lists and saves its requests, and can fail a build if one failed. Also keeps a proxy with MCP open,
  and shows and converts session and HAR files.
- Compare two requests side by side. AI clients can do it, too.
- Open sessions of Charles: `.chlz` and `.chlsj`.
- Start a browser or a terminal that goes through PeekWire, while the rest of the computer stays as
  it is. Neither the system proxy nor a trusted certificate is needed, except for Firefox on Windows
  and macOS.

## 0.3.0 (2026-12-23)

- Phones and other devices: scan a code, and a page on the phone shows how to connect it. Each device
  needs your permission.
- GraphQL requests show their operation, and gRPC, Protobuf and server-sent events are shown message
  by message. With your `.proto` files, Protobuf becomes readable JSON.
- Failures that GraphQL and gRPC report with status 200 are marked in the list.
- HTTP trailers are recorded, shown and saved.
- Apps can also use the proxy with SOCKS5.
- Go through another HTTP or SOCKS5 proxy, with exceptions.
- Reverse proxy: ports that stand in for a server.
- Client certificates for servers that ask for them.
- AI clients see operations, gRPC messages and trailers, without secrets.
- Fixed: on Windows, the system proxy stayed on if PeekWire was ended together with the program it was
  started from, such as a terminal or an editor that was updated.

## 0.2.0 (2026-12-22)

- Rules that change traffic: Allow, Block, Map Remote, Map Local, No Caching, Rewrite, Script,
  Breakpoint, DNS and Throttle. They work together in a fixed order. A rule can start from a
  recorded request.
- Breakpoints: look at a request or response, change it, and let it go on or stop it.
- The details of a request show which rules changed it and what the app had asked for.
- AI clients can make rules, continue paused requests and send requests. PeekWire asks you each time.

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
