# Development

Back to the [README](../README.md).

## Build and run

You need Rust 1.97 or later, Node.js 22.12 or later, CMake, a C compiler and the
[system packages for Tauri](https://tauri.app/start/prerequisites/).

```sh
cd apps/desktop
npm install
npm run tauri dev                     # the app
npm run tauri build -- --no-bundle    # optimized, in target/release
```

The window alone, in a browser and with invented traffic:

```sh
npm --prefix apps/desktop run dev     # http://localhost:1430
```

`?rows=100000` fills the list, `?rate=50` sets the new requests per second, and `?empty` starts as on
the first day. `node scripts/screenshots.mjs` makes the pictures of the README from it.

## Parts

One engine does the work for the window, the command line and AI clients.

| Folder | What is in it |
|---|---|
| `crates/core` | What rules match and change, without any network |
| `crates/engine` | The proxy: TLS, HTTP/1.1, HTTP/2, WebSocket, SOCKS5 |
| `crates/protocols` | GraphQL, gRPC, Protobuf and server-sent events |
| `crates/store` | Recorded traffic, session files, HAR, Charles, cURL, hiding of secrets |
| `crates/script` | JavaScript of rules, with limits on time and memory |
| `crates/platform` | System proxy, certificates, processes, browsers, terminals, Android |
| `crates/capture` | Running programs on Windows, in a process of its own with admin rights |
| `crates/android-relay` | Runs in the Android emulator and hands connections to PeekWire |
| `crates/mcp` | The server for AI clients |
| `crates/session` | All of this together, without a window |
| `crates/cli` | `peekwire-cli` |
| `apps/desktop` | The window: Tauri, React, TypeScript |

Two binaries are in the repository. `crates/capture/wintun` holds the signed `wintun.dll` from
[wintun.net](https://www.wintun.net/), unchanged. `scripts/android-relay.mjs` builds the relay again.

## Tests

```sh
npm --prefix apps/desktop run build   # first: the app contains the window
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
npm --prefix apps/desktop test
```

[CI](../.github/workflows/ci.yml) does this on Windows, macOS and Linux for every push to `main` and
every pull request. It also uses the real window and runs the tests that are ignored by default,
because they change the proxy, certificates or network of the whole computer. **Do not run those on
your own computer** unless you know what they change.

If one test fails only in CI, repeat that test and not the whole run:

```sh
gh workflow run ci.yml --ref <branch> -f os=ubuntu-latest -f times=5 \
  -f test="-p peekwire-platform --test launch"
```

`node scripts/check.mjs` runs most checks on your own computer, with `--quick` without the window. On
Windows it includes Linux through WSL. Set `PEEKWIRE_MAC` to a Mac that `ssh` can reach to include it.

## Release

1. Set the version in `Cargo.toml` and `apps/desktop/package.json`, and date its part of
   `CHANGELOG.md`.
2. Push a tag such as `v0.6.0`. The [release workflow](../.github/workflows/release.yml) builds the
   installers, installs and opens them, and puts them in a draft release. `scripts/notices.mjs` collects
   the licenses of others for them.
3. Read the draft and publish it.

Installers from the **Actions** page, without a release: start CI by hand with *installers* ticked.

## Design

The [plan](PLAN.md) and the [research](RESEARCH.md) tell what was decided and why. They are in Ukrainian.
