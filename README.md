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

**Status: early.** You can watch traffic, change it with rules, send requests again, save it and let
an AI assistant work with it, also from phones and with gRPC and GraphQL, in a window or from the
command line.
See the [plan](docs/PLAN.md) and the [research](docs/RESEARCH.md) (in Ukrainian).

## What works

- Decrypts HTTPS, HTTP/1.1, HTTP/2 and WebSocket traffic, through an HTTP or SOCKS5 proxy on one port.
- Reads GraphQL, gRPC, Protobuf and server-sent events, and marks failures that hide behind status 200.
- Shows the traffic of [phones](#phones) and other devices on your network.
- Starts a [browser or a terminal](#one-browser-or-terminal) that goes through it, while the rest of
  the computer stays as it is.
- On Windows, sees [running programs](#running-programs) that ignore a proxy.
- Turns the system proxy on, and back to what it was when you close the app or it crashes.
- Shows which app sent each request, and where its time went: DNS, connect, TLS, waiting.
- Filters by text, status, method, host, path, app and type, such as `status:4xx -image`.
  `op:` looks at the GraphQL operation.
- Shows content as formatted JSON, highlighted text, an image or hex.
- Compares two requests side by side: addresses, headers and bodies.
- Sends a request again, as it was or edited, and copies it as a cURL command.
- Opens what Charles saved as `.chlz` or in its JSON format, `.chlsj`.
- Saves and opens sessions and HAR files. Tokens, cookies and passwords are hidden unless you choose
  otherwise.
- Changes traffic with [rules](#rules), and stops it at breakpoints so that you can edit it.
- Explains failed connections, and can leave chosen hosts encrypted. If an app keeps refusing the
  certificate for a host, PeekWire leaves that connection alone and tells you.
- Lets an AI assistant find requests, explain failures and, if you allow it each time, make rules and
  send requests, over [MCP](#let-your-ai-work-with-the-traffic).

Its certificate is made on your computer, and the key stays there. The proxy only accepts
connections from the same computer until you turn on **Phones**, and then only from devices that you
let in.

## One browser or terminal

**Start** opens Chrome, Chromium, Edge, Brave or Firefox with a profile of its own, or a terminal.
Only they go through PeekWire, so you need neither the system proxy nor, except for Firefox on
Windows and macOS, a trusted certificate. Chromium-based browsers then say that they were started
with an unusual option: it lets them accept the certificate of PeekWire and no other.

In the terminal, `curl`, Git, Python, Node.js 24, Deno, Cargo, pip, npm and most other tools work
without settings. For a terminal that is already open, copy the line from the same menu. Java and
PowerShell's own web commands only accept a certificate that the system trusts. The Python that comes
with macOS ignores the setting for certificates: use another one, such as from Homebrew.

## Running programs

Some programs ignore the system proxy. On Windows, choose **Start, Running programs**, tick them and
turn the switch on. Windows asks for your permission each time. Then restart those programs, because
only their new connections are seen.

While this is on, all connections of the computer go through a network adapter that PeekWire makes
with [Wintun](https://www.wintun.net/). It passes those of other programs on to their servers. The
adapter disappears when you turn this off, close PeekWire, or it crashes. Good to know:

- The chosen programs have to trust the certificate of PeekWire, so trust it first. Programs that
  accept only their own certificate cannot be read.
- Connections may be interrupted for a moment when this is turned on or off, and when the network
  changes. After that, PeekWire sets everything up again.
- `ping` gets no answers while this is on. HTTP/3 of the chosen programs is refused, so that they
  use HTTP/2, which PeekWire can read.
- Windows on ARM is not supported.

## Android emulator

On a phone, most Android apps do not accept a certificate that the user installed. In an emulator
they do: PeekWire adds its own to those of the system, so you also see the traffic of apps made by
others.

1. Install [Android Studio](https://developer.android.com/studio), which brings the Android SDK.
2. Make a device under **Device Manager**, from an image named **Google APIs**. Those named Google
   Play keep their certificates to themselves.
3. In PeekWire, choose **Start, Android emulator** and press **Start** beside the device.

Then **Install an app** takes its `.apk` file, all of them if it has several, or an archive of them
(`.apks`, `.xapk`, `.apkm`). The list shows each app by its name, such as “YouTube (Android)”. Apps
that ignore a proxy are seen, too: the connections of the whole device are redirected, by rules in
its memory and a small program (`crates/android-relay`). When PeekWire is closed, they go to their
servers directly again. The certificate is also only in the memory, so a cold boot removes it.

Some apps do not work: those that accept only their own certificate, such as those of many banks,
and those that open only if Google Play installed them. On a computer with an ARM processor, such
as a Mac with Apple silicon, PeekWire sets only a proxy, so apps that ignore it are not seen and
all apps are listed as “Android emulator”.

## Phones

Open **Phones**, turn it on and scan the code with the phone. The page that opens lets the phone in
and shows the steps for iPhone or Android: set the proxy, install the certificate, check that it
works. The computer and the phone have to be in the same network, and the firewall of the computer
has to let PeekWire through.

On Android, apps accept the certificate only if their developer allows certificates that the user
installed. Browsers do. Turn the proxy off in the Wi-Fi settings of the phone when you are done, or
it has no internet while PeekWire is closed.

## Protocols and connections

- **gRPC and Protobuf.** Add your `.proto` files under **Settings, Protobuf**, and messages appear as
  JSON with their names. Without them, you see the numbers of the fields and their values.
- **Upstream proxy.** If your network reaches the internet through a proxy, enter it under
  **Settings, Connections**. HTTP and SOCKS5 work, with or without a password.
- **Reverse proxy.** For an app that cannot use a proxy: a port on this computer that stands in for a
  server. Point the app at `http://localhost:<port>`.
- **Client certificates.** If a server wants one (mTLS), add the `.p12`, `.pfx` or `.pem` file and
  the host it is for.

## Rules

Open **Rules**, or choose a request and then **Rule**. Rules work in this order, whatever order you
make them in:

| Rule | What it does |
|---|---|
| Allow, Block | Lets only matching requests through, or refuses them |
| Map Remote, Map Local | Sends requests to another server, or answers from a text, a file or a folder |
| No Caching | Always gets a fresh copy from the server |
| Rewrite | Changes headers, bodies, addresses, query parameters or the status |
| Script | Changes messages with JavaScript: `onRequest(request)` and `onResponse(response, request)` |
| Breakpoint | Stops messages until you continue, change or stop them |
| DNS, Throttle | Reaches a host at another IP address, or slows the network down |

An address such as `api.example.com/users/*` says which requests a rule is about. There is no limit
on the number of rules. They are kept in one readable file, `rules.json`.

## Let your AI work with the traffic

Open **AI access**, choose the hosts it may see and turn it on. PeekWire then shows a command like
this one for Claude Code, and settings for other assistants:

```sh
claude mcp add --transport http peekwire http://127.0.0.1:9091/mcp --header "Authorization: Bearer …"
```

Then ask: *which of my requests failed, and why?*

Or: *repeat the failed order with the right quantity*, or *answer /api/user with an empty list*.

It is off until you turn it on, needs a token and answers only on this computer. An assistant can
read and wait for requests on its own. Before it makes a rule, sends a request or continues a paused
one, PeekWire shows you exactly what will happen, and nothing happens until you allow it. It sees no
request to a host that you did not choose, and cannot change the rules that you made.
Cookies, and tokens and passwords that PeekWire recognises by their names, are replaced with
`HIDDEN`. The window lists everything it asked for. What it reads usually goes to its provider.

## In a terminal and in CI

`peekwire-cli` is the same program without a window, in one file. It needs no installation, no
system proxy and no trusted certificate:

```sh
peekwire-cli run -- npm test
peekwire-cli run --rules rules.json --save traffic.har --fail-on-error -- npm test
```

The command gets a proxy of its own, its requests are listed on stderr, and its exit code is passed
on. `--rules` takes a `rules.json` that the window saved, so the rules you tried by hand work in your
build, too. Without it, the rules of the window apply. A rule that cannot work ends the run before
the command starts.

| Command | What it does |
|---|---|
| `run -- <command>` | Runs a command whose traffic goes through PeekWire |
| `serve` | Keeps a proxy open, with reverse ports and MCP if you want |
| `show`, `convert` | Lists the requests in a session or HAR file, or changes its format |
| `rules` | Checks a file with rules |

`serve --ai-host api.example.com` lets an AI assistant see the traffic of that host. Before the
assistant changes anything, you are asked in the terminal. If nobody is at the terminal, the answer
is no. Tokens, cookies and passwords are hidden in all that is shown or saved, unless you add
`--with-secrets`. The files of the window are read and never changed.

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
- **Command line tools** often ignore the system proxy. Start them from the terminal under **Start**.

## Work on it

```sh
cargo test --workspace             # needs a built window: npm run build in apps/desktop
npm --prefix apps/desktop test
npm --prefix apps/desktop run dev  # the window in a browser, with invented traffic
```

To check everything before you push, including the real window:

```sh
node scripts/check.mjs             # on Windows this includes Linux, through WSL
node scripts/check.mjs --quick     # without the window
```

It reports all failures at once. Set `PEEKWIRE_MAC` to a Mac that `ssh` can reach, such as
`me@mac.local`, and it is checked at the same time.

`node scripts/installers.mjs` builds the installers for all three systems. It runs on Windows and
needs Docker and a Mac.

The tests in `crates/platform` that change the proxy and certificates of the computer are ignored.
CI runs them on all three systems.

Start CI after the local checks pass. If one test fails only there, repeat that test, not the whole run:

```sh
gh workflow run ci.yml --ref <branch> -f os=ubuntu-latest -f times=5 \
  -f test="-p peekwire-platform --test launch"
```

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

PeekWire for Windows contains `wintun.dll` by WireGuard LLC, unchanged and under
[its own license](crates/capture/wintun/LICENSE.txt).
