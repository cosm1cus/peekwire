# Guide

How to see and change traffic with PeekWire. Back to the [README](../README.md).

- [First steps](#first-steps)
- [Look at requests](#look-at-requests)
- [One browser or terminal](#one-browser-or-terminal)
- [One app](#one-app)
- [Running programs](#running-programs) (Windows)
- [Phones](#phones)
- [Android emulator](#android-emulator)
- [Rules](#rules)
- [Protocols and connections](#protocols-and-connections)
- [When something does not appear](#when-something-does-not-appear)

## First steps

1. **Trust the certificate.** PeekWire makes one on your computer and signs with it what it decrypts.
   Your system asks you to confirm. You can remove it in the settings at any time.
2. **Turn on System proxy.** Programs that follow the settings of the system now go through PeekWire.
   When you close it, the setting goes back to what it was, also after a crash. After a power cut,
   it goes back when you open PeekWire again. Until then, those programs have no internet. If you turn
   on **Put the old settings back after a power cut** in the settings, it goes back when you sign in.
   For that, PeekWire adds one command to those that run at the sign-in, only while the system proxy
   is on. The command removes itself.

You can do without both: [start one browser or terminal](#one-browser-or-terminal) instead.

**Firefox on Linux** has a certificate store of its own. Import the certificate from the settings by
hand. **Command line tools** often ignore the system proxy: start them from the terminal under **Start**.

## Look at requests

The list shows each request with the app that sent it. Choose one to see its headers, content and
where its time went: DNS, connect, TLS, waiting.

**Filter.** Write words, separated by spaces. All of them have to match, and `-` in front excludes.

| Filter | What it finds |
|---|---|
| `cart` | requests with this text anywhere in the row |
| `status:4xx -image` | errors of the client, without images |
| `method:post host:api.example.com` | by method and host |
| `host:=example.com` | this host only, without `api.example.com` |
| `path:/v2/ app:chrome type:json` | by path, app and type of the content |
| `op:AddToCart` | by GraphQL operation |

**Repeat** sends a request again, **Edit** changes it first, and **Compare** shows two side by side.

**Columns.** Drag the edge of a heading to make a column wider, or double-click it to fit the content.
**Columns** below the list hides and shows them.

**Several at once.** Shift-click chooses a range, Ctrl-click (⌘-click on a Mac) adds one, and Ctrl+A
takes all that the filter shows. Then copy, save or compare them.

**Copy and paste.** Right-click a request, an app, a host or a header to see what can be copied. On a
Mac, use ⌘ instead of Ctrl.

| Keys | What they do |
|---|---|
| Ctrl+C | copies the addresses of the chosen requests |
| Ctrl+Shift+C | copies them as cURL commands |
| Ctrl+V | makes a new request of an address or a cURL command. Nothing is sent before you click **Send** |
| Ctrl+N | begins an empty request |

Requests can also be copied as headers, bodies, HAR or a table for a spreadsheet. If there are cookies
or tokens in what you copied, PeekWire says so and can copy it without them.

**File** saves and opens sessions and HAR files, and opens what Charles saved as `.chlz` or `.chlsj`.
Tokens, cookies and passwords are hidden in saved files unless you choose otherwise.

## One app

**Start, One app…** lists the apps that sent something and those that are running. Choose one, and
only its requests and hosts are shown. All others are passed on without being decrypted, unless you
turn that off. **Show all apps** ends it, and so does closing PeekWire.

The app has to follow the system proxy, and if it was open before, quit it completely and open it
again. An app that goes through a helper of the system may be listed under another name.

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
- If a server cannot be reached, a chosen program first sees a connection and then its end, instead of
  an error at once.
- Very large UDP packets, which are sent in several pieces, are lost.
- Windows on ARM is not supported.

## Phones

Open **Phones**, turn it on and scan the code with the phone. The page that opens lets the phone in
and shows the steps for iPhone or Android: set the proxy, install the certificate, check that it
works. The computer and the phone have to be in the same network, and the firewall of the computer
has to let PeekWire through.

On Android, apps accept the certificate only if their developer allows certificates that the user
installed. Browsers do. Turn the proxy off in the Wi-Fi settings of the phone when you are done, or
it has no internet while PeekWire is closed.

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
all apps are listed as “Android emulator”. If you close such an emulator before PeekWire, it has no
internet the next time until PeekWire is open.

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

## Protocols and connections

- **gRPC and Protobuf.** Add your `.proto` files under **Settings, Protobuf**, and messages appear as
  JSON with their names. Without them, you see the numbers of the fields and their values.
- **Upstream proxy.** If your network reaches the internet through a proxy, enter it under
  **Settings, Connections**. HTTP and SOCKS5 work, with or without a password.
- **Reverse proxy.** For an app that cannot use a proxy: a port on this computer that stands in for a
  server. Point the app at `http://localhost:<port>`.
- **Client certificates.** If a server wants one (mTLS), add the `.p12`, `.pfx` or `.pem` file and
  the host it is for.

## When something does not appear

- **The app ignores the system proxy.** On Windows, use [Running programs](#running-programs). Else
  start it from the terminal under **Start**, or use a reverse proxy.
- **The app accepts only its own certificate.** Then its content cannot be read. After several refusals
  PeekWire leaves those connections alone, so that the app keeps working, and tells you.
- **A host must not be decrypted.** Add it in the settings: its connections pass unread.
