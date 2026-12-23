# Let your AI work with the traffic

PeekWire has an [MCP](https://modelcontextprotocol.io) server inside, for Claude Code and other
assistants that speak MCP. Back to the [README](../README.md).

Open **AI access**, tick the apps or hosts it may see and turn it on. PeekWire then shows a command like
this one for Claude Code, and settings for other assistants:

```sh
claude mcp add --transport http peekwire http://127.0.0.1:9091/mcp --header "Authorization: Bearer …"
```

Then ask: *which of my requests failed, and why?*

Or: *repeat the failed order with the right quantity*, or *answer /api/user with an empty list*.

Ticking an app adds the hosts it has used so far. New ones are not added by themselves, and requests of
other apps to the same hosts become visible, too.

It is off until you turn it on, needs a token and answers only on this computer. An assistant can
read and wait for requests on its own. Before it makes a rule, sends a request or continues a paused
one, PeekWire shows you exactly what will happen, and nothing happens until you allow it. It sees no
request to a host that you did not choose, and cannot change the rules that you made.
Cookies, and tokens and passwords that PeekWire recognises by their names, are replaced with
`HIDDEN`. The window lists everything it asked for. What it reads usually goes to its provider.

## What it can do

| Tool | What it does |
|---|---|
| `traffic_overview` | Shows which hosts and apps have traffic, with counts of failures |
| `find_requests` | Lists recorded requests by conditions |
| `get_request`, `read_body` | Shows one request, or a part of its content |
| `compare_requests` | Lists what differs between two requests |
| `wait_for_request` | Waits for a request while you repeat a step |
| `explain_failure` | Explains why a request failed, and how it differs from one that worked |
| `list_rules`, `paused_requests` | Shows the rules, and what waits at a breakpoint |
| `save_rule`, `delete_rule` | Makes, changes or deletes rules made by AI. **You must allow it** |
| `send_request` | Sends a recorded or a new request. **You must allow it** |
| `resume_request` | Continues, changes or stops a paused request. **You must allow it** |
| `await_approval` | Waits for your decision |

## Why it asks

Traffic can contain text that is written to mislead an AI. So an assistant cannot change anything
unless you allow it, each time, in the window of PeekWire. The window shows the exact rule or request.

Without a window, `peekwire-cli serve --ai-host api.example.com` does the same and asks in the
terminal: see [the command line](cli.md).
