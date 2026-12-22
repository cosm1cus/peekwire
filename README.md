<h1 align="center">PeekWire</h1>

<p align="center">
  <b>A free HTTP(S) debugger for you and your AI.</b><br>
  See, inspect and change the traffic of your apps on Windows, macOS and Linux.
</p>

<p align="center">
  <a href="https://github.com/cosm1cus/peekwire/actions/workflows/ci.yml"><img src="https://github.com/cosm1cus/peekwire/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-8b5cf6" alt="MIT or Apache-2.0 license"></a>
  <img src="https://img.shields.io/badge/Rust-2024-27272a?logo=rust&logoColor=white" alt="Rust 2024">
  <a href="https://ko-fi.com/cosm1cus"><img src="https://img.shields.io/badge/Ko--fi-support-7c3aed?logo=kofi&logoColor=white" alt="Support on Ko-fi"></a>
</p>

**Status: alpha.** You can watch traffic. Repeating and changing requests, saved sessions and the
MCP server for AI clients come next. There are no installers yet.
See the [plan](docs/PLAN.md) and the [research](docs/RESEARCH.md) (in Ukrainian).

## What works

- Decrypts HTTPS, HTTP/1.1, HTTP/2 and WebSocket traffic.
- Turns the system proxy on, and back to what it was when you close the app or it crashes.
- Shows which app sent each request, and where its time went: DNS, connect, TLS, waiting.
- Filters by text, status, method, host, path, app and type, such as `status:4xx -image`.
- Shows content as formatted JSON, highlighted text, an image or hex.
- Explains failed connections, and can leave chosen hosts encrypted.

Its certificate is made on your computer, and the key stays there. The proxy only accepts
connections from the same computer.

## Run it

You need Rust 1.97 or later, Node.js 22.12 or later, CMake, a C compiler and the
[system packages for Tauri](https://tauri.app/start/prerequisites/).

```sh
cd apps/desktop
npm install
npm run tauri dev
```

The window guides you through the certificate and the system proxy.

- **Firefox on Linux** has a certificate store of its own. Import the certificate from the settings
  by hand.
- **Command line tools** often ignore the system proxy. The first screen shows how to start `curl`.

## Work on it

```sh
cargo test --workspace             # needs a built window: npm run build in apps/desktop
npm --prefix apps/desktop test
npm --prefix apps/desktop run dev  # the window in a browser, with invented traffic
```

The tests in `crates/platform` that change the proxy and certificates of the computer are ignored.
CI runs them on all three systems.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
