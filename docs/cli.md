# In a terminal and in CI

Back to the [README](../README.md).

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
is no. Breakpoints only work for those hosts and while somebody is at the terminal. Otherwise they are
left out. Tokens, cookies and passwords are hidden in all that is shown or saved, unless you add
`--with-secrets`. The files of the window are read and never changed.

`peekwire-cli <command> --help` lists all options.
