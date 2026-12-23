<p align="center">
  <img src="apps/desktop/src-tauri/icons/128x128@2x.png" width="96" alt="PeekWire icon">
</p>

<h1 align="center">PeekWire</h1>

<p align="center">
  <b>A free HTTP(S) debugger for you and your AI.</b><br>
  See, inspect and change the traffic of your apps on Windows, macOS and Linux.
</p>

<p align="center">
  <a href="https://github.com/cosm1cus/peekwire/actions/workflows/ci.yml"><img src="https://github.com/cosm1cus/peekwire/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/cosm1cus/peekwire/releases/latest"><img src="https://img.shields.io/github/v/release/cosm1cus/peekwire?color=8b5cf6" alt="Latest release"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-8b5cf6" alt="MIT or Apache-2.0 license"></a>
  <img src="https://img.shields.io/badge/Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-27272a" alt="Windows, macOS and Linux">
  <img src="https://img.shields.io/badge/Rust-2024-27272a?logo=rust&logoColor=white" alt="Rust 2024">
  <img src="https://img.shields.io/badge/Tauri-2-27272a?logo=tauri&logoColor=white" alt="Tauri 2">
  <a href="https://ko-fi.com/cosm1cus"><img src="https://img.shields.io/badge/Ko--fi-support-7c3aed?logo=kofi&logoColor=white" alt="Support on Ko-fi"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="docs/guide.md">Guide</a> ·
  <a href="docs/ai.md">AI</a> ·
  <a href="docs/cli.md">Command line</a> ·
  <a href="docs/development.md">Development</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <img src="docs/images/window.png" width="860" alt="The list of requests, and a GraphQL request that failed although its status is 200">
</p>

An alternative to Proxyman and Charles with no paid features, no limits, no account and no telemetry.
It is young: expect rough edges, and please [report them](https://github.com/cosm1cus/peekwire/issues).

## Highlights

- **All HTTP traffic, readable.** HTTPS, HTTP/1.1, HTTP/2 and WebSocket, with GraphQL, gRPC, Protobuf
  and server-sent events shown message by message. Failures that hide behind status 200 are marked.
- **It knows which app sent a request**, and where the time went: DNS, connect, TLS, waiting.
- **Rules without limits.** Map to another server or a file, rewrite, block, slow down, stop at a
  breakpoint, or change messages with JavaScript.
- **Made for AI, too.** Claude Code and other MCP clients find requests, explain failures and suggest
  rules. They see only the hosts you choose, without your secrets, and change nothing until you allow it.
- **Apps that ignore a proxy.** On Windows, tick a running program and see its traffic. In an Android
  emulator, see the apps of others with their HTTPS.
- **Phones.** Scan a code, and a page on the phone shows how to connect it.
- **One browser or terminal.** Start it from PeekWire, and the rest of the computer stays as it is.
- **The same rules in CI.** `peekwire-cli run -- npm test` needs no window and no trusted certificate.
- **Your files.** Sessions, HAR and cURL, and it opens what Charles saved.

## A closer look

<table>
  <tr>
    <td width="50%"><img src="docs/images/rules.png" alt="The list of rules"></td>
    <td width="50%"><img src="docs/images/ai.png" alt="An AI assistant asks to add a rule"></td>
  </tr>
  <tr>
    <td align="center"><b>Rules</b>: they work in one clear order</td>
    <td align="center"><b>AI access</b>: you see exactly what will happen</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/programs.png" alt="A list of running programs, two of them chosen"></td>
    <td width="50%"><img src="docs/images/phones.png" alt="A code for phones, and two connected devices"></td>
  </tr>
  <tr>
    <td align="center"><b>Running programs</b>: even those that ignore a proxy (Windows)</td>
    <td align="center"><b>Phones</b>: each device needs your permission</td>
  </tr>
</table>

## Install

From the [latest release](https://github.com/cosm1cus/peekwire/releases/latest):

- **Windows 10 / 11:** `PeekWire_<version>_x64-setup.exe`. The installer is not signed yet, so
  SmartScreen may warn the first time: *More info → Run anyway*.
- **macOS:** `PeekWire_<version>_universal.dmg`, for Apple silicon and Intel. Drag the app to
  Applications. It is not notarized yet, so macOS refuses to open it the first time: allow it in
  *System Settings → Privacy & Security → Open Anyway*.
- **Linux:** `PeekWire_<version>_amd64.deb` for Ubuntu 22.04, Debian 12 or later, or
  `PeekWire_<version>_amd64.AppImage` for others.
- **Without a window:** `peekwire-cli_<version>_…` for the same systems, one file in an archive.

The SHA-256 of every file is in `SHA256SUMS`. PeekWire then guides you through the certificate and the
system proxy.

### From source

You need Rust 1.97 or later, Node.js 22.12 or later, CMake, a C compiler and the
[system packages for Tauri](https://tauri.app/start/prerequisites/).

```sh
git clone https://github.com/cosm1cus/peekwire.git
cd peekwire/apps/desktop
npm install
npm run tauri build -- --no-bundle
```

The program is then `target/release/peekwire` in the folder `peekwire`.

## Let your AI work with the traffic

Open **AI access**, tick the apps or hosts it may see and turn it on. PeekWire shows a command for Claude Code
and settings for other assistants. Then ask:

> Which of my requests failed, and why?

> Repeat the failed order with the right quantity.

> Answer /api/user with an empty list.

More: [what an assistant can do, and what needs your permission](docs/ai.md).

## Documentation

| Page | What is in it |
|---|---|
| [Guide](docs/guide.md) | First steps, filters, browsers and terminals, running programs, phones, Android, rules, protocols |
| [AI](docs/ai.md) | Connecting an assistant, its tools, permissions |
| [Command line](docs/cli.md) | `peekwire-cli` in a terminal and in CI |
| [Development](docs/development.md) | Building, the parts of the code, tests, releases |
| [Security](SECURITY.md) | What PeekWire promises, and how to report a problem |
| [Changelog](CHANGELOG.md) | What changed in each version |

## What it cannot do

- Read apps that accept only their own certificate, such as those of many banks. PeekWire leaves their
  connections alone, so that they keep working.
- Read HTTP/3. Browsers and most apps use HTTP/2 instead when they go through a proxy.
- See running programs that ignore a proxy on macOS and Linux.
- Look like your browser to a server: the TLS handshake is that of PeekWire. Sites with strict
  protection against bots may refuse it.

## Privacy

- **Nothing is sent to us.** PeekWire has no telemetry, no account and no update checks. An AI assistant
  that you connect usually sends what it reads to its provider.
- **The certificate is yours.** It is made on your computer, and its key stays there. Remove it in the
  settings when you no longer need it.
- **Traffic stays in memory** until you save it.
- **Only this computer** can use the proxy, until you turn on **Phones** and let a device in.
- **Settings, rules and the certificate** are in `%APPDATA%\io.github.cosm1cus.peekwire` on Windows,
  `~/Library/Application Support/io.github.cosm1cus.peekwire` on macOS and
  `~/.local/share/io.github.cosm1cus.peekwire` on Linux.

Use PeekWire only for traffic that you are allowed to see.

## Support

PeekWire is free and stays free. If it saves you time, you can
[buy me a coffee on Ko-fi](https://ko-fi.com/cosm1cus). Bug reports and ideas in
[issues](https://github.com/cosm1cus/peekwire/issues) help just as much.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

PeekWire for Windows contains `wintun.dll` by WireGuard LLC, unchanged and under
[its own license](crates/capture/wintun/LICENSE.txt). Each download has the licenses of everything by
others in `THIRD-PARTY-NOTICES.html`.

## Credits

[rama](https://github.com/plabayo/rama) · [rustls](https://github.com/rustls/rustls) ·
[Tauri](https://tauri.app) · [QuickJS](https://bellard.org/quickjs/) ·
[CodeMirror](https://codemirror.net) · [Wintun](https://www.wintun.net/)
