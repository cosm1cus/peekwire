// Uses the real window on Windows like a person would: sends requests again,
// edits one, saves and opens files, makes rules, stops at a breakpoint, and
// works like an AI client that needs permission. Looks at GraphQL and gRPC, adds
// a reverse port and, in CI, lets phones in.
// node window.mjs <app> <new folder for its data> [--ci] [--programs] [--stay]
// --ci also uses the clipboard, trusts a certificate and listens to the network,
// so run it only there. --programs opens a browser and a terminal, as --ci does.
import { execFile, execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import { dirname, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { promisify } from "node:util";
import zlib from "node:zlib";

const [app, folder, ...flags] = process.argv.slice(2);
const data = resolve(folder);
const [ORIGIN, REVERSE, PROXY, MCP, DEBUG] = [8123, 8124, 9190, 9191, 9333];
mkdirSync(data, { recursive: true });
const schema = join(data, "shop.proto");
writeFileSync(
  schema,
  `syntax = "proto3"; package shop;
  service Orders { rpc Get(Order) returns (Order); }
  message Order { string note = 1; }`,
);
writeFileSync(
  join(data, "settings.json"),
  JSON.stringify({
    port: PROXY,
    ai: { enabled: true, port: MCP, hosts: ["127.0.0.1"] },
    schemas: [schema],
  }),
);
/** One gRPC message with `note`. */
const framed = (note) => Buffer.from([0, 0, 0, 0, note.length + 2, 10, note.length, ...Buffer.from(note)]);

// A shop with a fault: quantities must be numbers.
const seen = [];
const origin = http.createServer((request, response) => {
  const chunks = [];
  request.on("data", (chunk) => chunks.push(chunk));
  request.on("end", () => {
    const text = Buffer.concat(chunks).toString();
    seen.push([request.method, request.url, text]);
    const reply = (status, value, headers = {}) => {
      response.writeHead(status, { "content-type": "application/json", ...headers });
      response.end(headers["content-encoding"] ? zlib.gzipSync(value) : value);
    };
    if (request.method === "GET") {
      const headers = { "content-encoding": "gzip", "set-cookie": "sid=verysecretcookie" };
      return reply(200, '{"items":[{"id":1,"name":"Чай"}]}', headers);
    }
    if (request.url === "/graphql") {
      return reply(200, '{"data":null,"errors":[{"message":"sold out"}]}');
    }
    if (request.url === "/shop.Orders/Get") {
      return reply(200, framed("near the door"), { "content-type": "application/grpc-web+proto" });
    }
    if (Number.isInteger(JSON.parse(text).quantity)) return reply(201, '{"order":77}');
    reply(422, '{"error":"validation_failed","message":"quantity must be an integer"}');
  });
});
await new Promise((ready) => origin.listen(ORIGIN, "127.0.0.1", ready));

const start = (more = {}) =>
  spawn(resolve(app), {
    env: { ...process.env, PEEKWIRE_DATA_DIR: data, ...more },
    stdio: "inherit",
  });
// The first copy crashes. The next one has to open although WebView2 is still ending.
const first = start();
await sleep(6000);
first.kill();
await new Promise((ended) => (first.exitCode ?? first.signalCode) === null ? first.once("exit", ended) : ended());
const child = start({
  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${DEBUG}`,
});

const ended = [];
child.on("exit", (...how) => ended.push(...how));

const check = (name, passed, detail = "") => {
  console.log(passed ? "ok  " : "FAIL", name, passed ? "" : detail);
  if (!passed) process.exitCode = 1;
};

/** Through the proxy, like a program that was told to use it. */
const ask = (method, path, body, wanted = "status", type = "application/json") =>
  new Promise((done, failed) => {
    const request = http.request(
      {
        host: "127.0.0.1",
        port: PROXY,
        method,
        path: `http://127.0.0.1:${ORIGIN}${path}`,
        headers: { Authorization: "Bearer topsecrettoken", "Content-Type": type },
      },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () => done(wanted === "text" ? Buffer.concat(chunks).toString() : response.statusCode));
      },
    );
    request.on("error", failed);
    request.end(body);
  });

const until = async (what, attempt, tries = 80) => {
  for (let i = 0; i < tries; i++) {
    const value = await Promise.resolve().then(attempt).catch(() => undefined);
    if (value) return value;
    await sleep(250);
  }
  throw new Error(`waited too long for ${what}`);
};

const powershell = (script) => execFileSync("powershell", ["-NoProfile", "-Command", script]).toString();

/**
 * Fill in the file dialog of the app and confirm it: with "messages", which do
 * not take the focus, or with the "keyboard".
 */
const answerDialog = (path, way) =>
  execFileSync("powershell", ["-NoProfile", "-Command", `
    $ErrorActionPreference = 'Stop'
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $A = [System.Windows.Automation.AutomationElement]
    function By($property, $value) { New-Object System.Windows.Automation.PropertyCondition $property, $value }
    $app = By $A::ProcessIdProperty ${child.pid}
    $class = By $A::ClassNameProperty '#32770'
    foreach ($i in 1..60) {
      $main = $A::RootElement.FindFirst('Children', $app)
      $dialog = if ($main) { if ($main.Current.ClassName -eq '#32770') { $main } else { $main.FindFirst('Descendants', $class) } }
      if ($dialog) { break }
      Start-Sleep -Milliseconds 250
    }
    foreach ($i in 1..40) {
      foreach ($id in '1001', '1148') {
        $both = New-Object System.Windows.Automation.AndCondition (By $A::AutomationIdProperty $id), (By $A::ClassNameProperty 'Edit')
        $edit = $dialog.FindFirst('Descendants', $both)
        if ($edit) { break }
      }
      if ($edit) { break }
      Start-Sleep -Milliseconds 250
    }
    Add-Type -Namespace Win -Name Api -MemberDefinition @'
      [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr w, string text);
      [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr w, System.Text.StringBuilder text);
      [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
      [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
'@
    $field = [IntPtr]$edit.Current.NativeWindowHandle
    $window = [IntPtr]$dialog.Current.NativeWindowHandle
    # An answer before the dialog is ready counts as cancelling.
    foreach ($i in 1..40) {
      if ([Win.Api]::IsWindowVisible($window)) { break }
      Start-Sleep -Milliseconds 250
    }
    Start-Sleep -Milliseconds 1500
    if ('${way}' -eq 'keyboard') {
      Add-Type -AssemblyName System.Windows.Forms
      $edit.SetFocus()
      [System.Windows.Forms.SendKeys]::SendWait('^a')
      [System.Windows.Forms.SendKeys]::SendWait('${path}')
      [System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
      exit 0
    }
    # It fills in its own name while it opens, so make sure that this one stays.
    foreach ($i in 1..15) {
      # Windows Server ignores a name that was only set (WM_SETTEXT), so select
      # everything (EM_SETSEL) and type over it (WM_CHAR).
      [void][Win.Api]::PostMessage($field, 0xB1, [IntPtr]::Zero, [IntPtr](-1))
      foreach ($c in '${path}'.ToCharArray()) {
        [void][Win.Api]::PostMessage($field, 0x102, [IntPtr][int]$c, [IntPtr]1)
      }
      Start-Sleep -Milliseconds 400
      # WM_GETTEXT, then WM_COMMAND with IDOK.
      $now = New-Object System.Text.StringBuilder 1024
      [void][Win.Api]::SendMessage($field, 0x0D, [IntPtr]1024, $now)
      if ($now.ToString() -ne '${path}') { continue }
      [void][Win.Api]::PostMessage($window, 0x111, [IntPtr]1, [IntPtr]::Zero)
      foreach ($j in 1..12) {
        Start-Sleep -Milliseconds 250
        if (-not [Win.Api]::IsWindowVisible($window)) { exit 0 }
      }
    }
    throw "the dialog stayed open with '$now'"
  `]);

const useDialog = async (open, path, what, done) => {
  await open();
  answerDialog(path, "messages");
  // Only in CI is there nobody else at the keyboard.
  if (!flags.includes("--ci")) return until(what, done);
  try {
    return await until(what, done, 24);
  } catch {
    console.log(`using the keyboard for ${what}`);
    await open();
    answerDialog(path, "keyboard");
    return until(what, done);
  }
};

try {
  const page = await until("the window", async () => {
    const list = await (await fetch(`http://127.0.0.1:${DEBUG}/json`)).json();
    return list.find((target) => target.type === "page");
  });
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((open) => (socket.onopen = open));
  const waiting = new Map();
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    waiting.get(message.id)?.(message.result);
  };
  let calls = 0;
  const cdp = (method, params) =>
    new Promise((done) => {
      waiting.set(++calls, done);
      socket.send(JSON.stringify({ id: calls, method, params }));
    });
  const run = async (expression) => {
    const options = { awaitPromise: true, returnByValue: true };
    const { result, exceptionDetails } = await cdp("Runtime.evaluate", { expression, ...options });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? "failed");
    return result.value;
  };
  const picture = async (name) => {
    const { data: image } = await cdp("Page.captureScreenshot", {});
    writeFileSync(join(data, `${name}.png`), Buffer.from(image, "base64"));
  };
  const text = (selector) => run(`document.querySelector(${JSON.stringify(selector)})?.textContent ?? ""`);
  const click = (label, root = "body") =>
    until(`the button ${label}`, () =>
      run(`(() => {
        const all = [...document.querySelectorAll(${JSON.stringify(`${root} button`)})];
        const found = all.find((b) => b.textContent.trim().startsWith(${JSON.stringify(label)}) && !b.disabled);
        found?.click();
        return Boolean(found);
      })()`),
    );
  const choose = (part) =>
    until(`the row ${part}`, () =>
      run(`(() => {
        const row = [...document.querySelectorAll(".scroller .row")].find((r) => r.textContent.includes(${JSON.stringify(part)}));
        row?.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
        return Boolean(row);
      })()`),
    );
  const fill = (selector, value) =>
    until(selector, () =>
      run(`(() => {
        const field = document.querySelector(${JSON.stringify(selector)});
        if (!field) return false;
        Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, ${JSON.stringify(value)});
        field.dispatchEvent(new Event("input", { bubbles: true }));
        return true;
      })()`),
    );

  await until("the proxy", () => ask("GET", "/api/products?token=urlsecret"));
  check("a bad order is refused", (await ask("POST", "/api/orders", '{"quantity":"two"}')) === 422);

  await choose("422POST");
  await click("Repeat", ".detail-head");
  await until("the repeated request", () => seen.filter(([method]) => method === "POST").length === 2);
  check("repeat sends the same body", seen.at(-1)[2] === '{"quantity":"two"}', seen.at(-1)[2]);
  await until("the row", async () => (await text(".row[aria-selected=true]")).includes("PeekWire"));

  await click("Edit", ".detail-head");
  await fill(".composer label:nth-of-type(2) textarea", '{"quantity":2}');
  await picture("edit");
  await click("Send", ".composer");
  await until("the edited request", async () => (await text(".detail-head")).startsWith("201"));
  check("the edited request succeeds", seen.at(-1)[2] === '{"quantity":2}', seen.at(-1)[2]);

  await click("Compare", ".detail-head");
  await click("With the previous", ".detail-head");
  const compared = await until("the comparison", async () => {
    const shown = await text("dialog.compare");
    return shown.includes("422") && shown.includes("must be an integer") && shown;
  });
  check("the comparison shows both answers", compared.includes("201"), compared);
  await picture("compare");
  await click("Close", "dialog.compare");

  if (flags.includes("--ci")) {
    await click("Copy", ".detail-head");
    await click("cURL command for", ".detail-head");
    await until("the copied command", async () => (await text(".detail-head")).includes("Copied"));
    const command = execFileSync("powershell", ["-NoProfile", "-Command", "Get-Clipboard -Raw"]).toString();
    const before = seen.length;
    writeFileSync(join(data, "copied.ps1"), command);
    for (const shell of ["powershell", "pwsh"]) {
      const options = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(data, "copied.ps1")];
      // Not in sync, because the shop has to answer meanwhile.
      await promisify(execFile)(shell, options, { timeout: 30_000 });
    }
    check("the copied command works", seen.length === before + 2 && seen.at(-1)[2] === '{"quantity":2}', command);
  }

  for (const [format, name] of [["session", "saved.peekwire"], ["HAR", "saved.har"]]) {
    const file = join(data, name);
    const total = Number(/^\d+/.exec(await text(".count"))[0]);
    const save = async () => {
      await click("File", ".toolbar");
      await click("Save", ".toolbar");
      if (format === "HAR") await run(`document.querySelectorAll("[name=format]")[1].click()`);
      await click("Choose a place", "dialog");
    };
    await useDialog(save, file, name, () => existsSync(file));
    await sleep(300);
    const open = async () => {
      await click("File", ".toolbar");
      await click("Open", ".toolbar");
    };
    const listed = await useDialog(open, file, `${name} in the list`, async () => {
      const sidebar = await text(".sidebar");
      return sidebar.includes(name) && sidebar;
    });
    check(`${format}: everything comes back`, listed.includes(`${name}${total}`), listed);
  }
  const har = readFileSync(join(data, "saved.har"), "utf8");
  const secrets = ["topsecrettoken", "verysecretcookie", "urlsecret"];
  check("HAR hides secrets", secrets.every((secret) => !har.includes(secret)));
  check("HAR keeps the content", har.includes("quantity must be an integer"));

  if (flags.includes("--ci")) {
    execFileSync("certutil", ["-addstore", "Root", join(data, "ca.pem")]);
    // Every action looks at the certificate again.
    await click("Recording");
    await click("Paused");
    await until("trust", async () => !(await text(".toolbar")).includes("not trusted"));
    // Knows only the certificates it brings along, like some desktop apps.
    const issuer = () => {
      const { stdout } = spawnSync(
        "C:/Program Files/Git/usr/bin/openssl.exe",
        ["s_client", "-proxy", `127.0.0.1:${PROXY}`, "-connect", "example.com:443"]
          .concat(["-servername", "example.com", "-verify_return_error"]),
        { input: "", timeout: 20_000 },
      );
      // Of the first certificate in the chain, shown even if it is refused.
      return /^ 0 s:.*\r?\n +i:(.*)/m.exec(stdout)?.[1].trim() ?? "";
    };
    const issuers = [];
    while (issuers.length < 8 && (issuers.length === 0 || issuers.at(-1).includes("PeekWire"))) {
      issuers.push(issuer());
    }
    console.log(issuers);
    check("a host is passed on after refusals", issuers.length > 2 && issuers.length < 8);
    await until("the saved host", () =>
      readFileSync(join(data, "settings.json"), "utf8").includes('"example.com"'),
    );
    await choose("not decrypted");
    await until("the reason", async () => (await text(".explanation")).includes("refused"));
    await picture("refused");
    await click("Decrypt again", ".explanation");
    await sleep(500);
    check("it can be decrypted again", issuer().includes("PeekWire"));
  }

  const token = readFileSync(join(data, "ai-token"), "utf8");
  const tool = async (name, args) => {
    const response = await fetch(`http://127.0.0.1:${MCP}/mcp`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${token}`,
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name, arguments: args },
      }),
    });
    return response.text();
  };
  // Answer the products from a text, starting from a real request.
  const products = (query) => ask("GET", `/api/products?${query}`, undefined, "text");
  await products("real");
  await choose("/api/products?real");
  await click("Rule", ".detail-head");
  await click("Map Local", ".detail-head");
  const suggested = await until("the suggested text", () =>
    run(`document.querySelector("[aria-label='Text of the body']")?.value`),
  );
  check("Map Local begins with the real answer", suggested.includes("Чай"), suggested);
  await fill("[aria-label='Text of the body']", '{"items":"mapped"}');
  await picture("rule");
  await click("Save", ".rules");
  await until("the closed dialog", async () => !(await run(`Boolean(document.querySelector("dialog"))`)));
  check("the rule answers", (await products("mapped")) === '{"items":"mapped"}');
  // Built by the tests, but not by everything that starts this script.
  const cli = join(dirname(app), "peekwire-cli.exe");
  if (existsSync(cli)) {
    const url = `http://127.0.0.1:${ORIGIN}/api/products?cli`;
    const args = ["--data-dir", data, "run", "--", "curl.exe", "-sS", "--noproxy", "", url];
    const { stdout, stderr } = spawnSync(cli, args, { timeout: 20_000 });
    check("the same rule answers without the window", stdout.toString() === '{"items":"mapped"}', `${stdout}${stderr}`);
  }
  await choose("/api/products?mapped");
  await until("the applied rule", async () => (await text(".by-rules")).includes("Map Local"));

  // Change an order at a breakpoint.
  await click("Rules", ".toolbar");
  await click("New rule", ".rules");
  await click("Breakpoint", ".rules [role=menu]");
  await fill(".rules .code-input", `127.0.0.1:${ORIGIN}/api/orders`);
  await run(`document.querySelectorAll(".rules fieldset input")[1].click()`);
  await click("Save", ".rules");
  await until("both rules", async () => (await run(`document.querySelectorAll(".rules .rule").length`)) === 2);
  await picture("rules");
  await click("Close", ".rules");
  const order = ask("POST", "/api/orders", '{"quantity":"three"}');
  await click("Review", ".waiting");
  await fill(".composer label:nth-of-type(2) textarea", '{"quantity":3}');
  await picture("breakpoint");
  await click("Continue", ".composer");
  check("the changed order succeeds", (await order) === 201, await order);
  check("the server got the change", seen.at(-1)[2] === '{"quantity":3}', seen.at(-1)[2]);
  await until("nothing to wait for", async () => (await text(".waiting")) === "");

  const answer = await tool("find_requests", {});
  check("AI clients find requests", answer.includes("/api/orders"), answer);
  check("AI clients see no secrets", secrets.every((secret) => !answer.includes(secret)));

  // Nothing changes before the user has agreed.
  const rule = {
    name: "From AI",
    url: `127.0.0.1:${ORIGIN}/api/products`,
    action: { kind: "rewrite", edits: [{ on: "response", change: "setBody", value: "by AI" }] },
  };
  const list = async () => JSON.stringify(await tool("list_rules", {}));
  for (const [choice, expected] of [["Deny", false], ["Allow", true]]) {
    const saved = tool("save_rule", rule);
    await until("the question", async () => (await text("dialog")).includes("From AI"));
    check(`before "${choice}", there is no rule`, !(await list()).includes("From AI"));
    if (expected) await picture("approval");
    await click(choice, "dialog");
    const result = await saved;
    check(`after "${choice}", there is ${expected ? "a" : "no"} rule`, (await list()).includes("From AI") === expected, result);
  }
  check("both rules work together", (await products("both")) === "by AI");
  // Protocols whose failures hide behind a good status, or in binary.
  const query = { query: "mutation AddItem($id: ID!) { add(id: $id) { total } }", variables: { id: 7 } };
  await ask("POST", "/graphql", JSON.stringify(query));
  await choose("mutation AddItem");
  await until("the GraphQL failure", async () => (await text(".explanation")).includes("sold out"));
  await ask("POST", "/shop.Orders/Get", framed("order 5"), "status", "application/grpc-web+proto");
  await choose("/shop.Orders/Get");
  await until("the gRPC message", async () => (await text(".side:last-child")).includes("near the door"));
  check("gRPC messages have names", (await text(".side:last-child .code")).includes('"note"'));
  await picture("grpc");

  // An application that cannot use a proxy.
  await run(`document.querySelector(".controls button:last-child").click()`);
  await click("Connections", "dialog");
  await fill("[aria-label='Port on this computer']", String(REVERSE));
  await fill("[aria-label='Address of the server']", `http://127.0.0.1:${ORIGIN}`);
  await click("Add port", "dialog");
  await until("the reverse port", async () => (await text("dialog .entries")).includes(REVERSE));
  await picture("connections");
  await click("Close", "dialog");
  const direct = await fetch(`http://127.0.0.1:${REVERSE}/api/reverse`);
  check("a reverse port leads to the server", direct.ok && seen.at(-1)[1] === "/api/reverse", seen.at(-1));
  await choose("/api/reverse");

  if (flags.includes("--ci")) {
    await click("Phones", ".toolbar");
    // Waits until the state is known: before that, the switch ignores clicks.
    await click("Off", "dialog");
    const link = await until("the link for phones", () => text(".phone code"));
    const setup = await (await fetch(link)).text();
    check("the link for phones leads to PeekWire", setup.includes("PeekWire is running"), link);
    await picture("phones");
    await click("On", "dialog");
    await until("the closed network", async () => (await text(".phone")) === "");
    await click("Close", "dialog");
  }

  if (flags.includes("--ci") || flags.includes("--programs")) {
    await click("Start", ".toolbar");
    await click("Edge", ".toolbar");
    await until("the traffic of the browser", async () => (await text(".sidebar")).includes("msedge"));
    await fill(".filter", "app:msedge status:2xx");
    await until("a page of the browser", async () => /^[1-9]/.test(await text(".count")));
    await fill(".filter", "");
    await click("Start", ".toolbar");
    await click("Terminal", ".toolbar");
    // Ends the browser, too.
    const programs = () =>
      powershell(`Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $PID -and
        $_.CommandLine -like '*${data}*' -and $_.Name -in 'msedge.exe', 'pwsh.exe', 'powershell.exe' } |
        ForEach-Object { $_.Name; if ($env:PEEKWIRE_THEN -eq 'stop') { Stop-Process $_.ProcessId -Force -ErrorAction Ignore } }`);
    const terminal = await until("the terminal", () => /pwsh|powershell/.test(programs()) && programs());
    check("a terminal opens", terminal.includes("msedge"), terminal);
    await picture("programs");
    process.env.PEEKWIRE_THEN = "stop";
    programs();
    delete process.env.PEEKWIRE_THEN;
  }

  await click("AI access");
  await until("the log", async () => (await text(".log")).includes("find_requests"));
  await picture("ai");
  await click("Close", "dialog");
  await picture("window");
  check("no error is shown", (await text(".notice")) === "", await text(".notice"));

  // For trying things by hand, such as a real AI client.
  if (flags.includes("--stay")) await sleep(50_000);
  socket.close();
} catch (error) {
  check("the scenario", false, error);
  console.log(ended.length ? `the app ended with ${ended}` : "the app is still running");
  // Shows system dialogs, too, and where files ended up.
  if (flags.includes("--ci")) {
    const find = `Get-ChildItem '${data}', $HOME -Recurse -File -Include *.peekwire*, *.har* -ErrorAction SilentlyContinue | % FullName`;
    console.log(execFileSync("powershell", ["-NoProfile", "-Command", find]).toString());
    execFileSync("powershell", ["-NoProfile", "-Command", `
      Add-Type -AssemblyName System.Windows.Forms, System.Drawing
      $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
      $image = New-Object System.Drawing.Bitmap $area.Width, $area.Height
      [System.Drawing.Graphics]::FromImage($image).CopyFromScreen(0, 0, 0, 0, $area.Size)
      $image.Save('${join(data, "failed.png")}')`]);
  }
} finally {
  child.kill();
  origin.close();
  origin.closeAllConnections();
}
