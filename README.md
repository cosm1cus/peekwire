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

**Status: early prototype.** The proxy engine works; there is no app to install yet.
See the [plan](docs/PLAN.md) and the [research](docs/RESEARCH.md) (in Ukrainian).

## Try the engine

You need Rust 1.97 or later, CMake and a C compiler.

```sh
cargo run --example watch -- ca.pem
curl -x http://127.0.0.1:9090 --cacert ca.pem https://example.com
```

On Windows, add `--ssl-no-revoke` to `curl`.

## Test

```sh
cargo test --workspace
```

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
