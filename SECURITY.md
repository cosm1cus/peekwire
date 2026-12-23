# Security

PeekWire reads encrypted traffic, so its safety matters. Please report a problem privately: open
**Security, Report a vulnerability** on
[GitHub](https://github.com/cosm1cus/peekwire/security/advisories/new). Do not open a public issue
for it, and remove tokens, cookies and personal data from what you send.

Only the latest version gets fixes.

## What PeekWire promises

- The key of its certificate is made on your computer, is different on each one, and stays there in a
  file that only you can read.
- The proxy, the reverse ports and the server for AI clients accept connections only from the same
  computer. **Phones** opens the proxy and the reverse ports to your network, and then only to devices
  that you let in.
- It checks the certificates of servers and shows failures.
- AI clients need a token, see only the hosts that you chose, and change nothing without your
  permission. Cookies, and tokens and passwords that PeekWire recognises, are hidden from them.
- Saved files hide the same secrets unless you choose otherwise.
- On Windows, only the small helper for **Running programs** gets admin rights, after Windows asked you.

If one of these does not hold, that is a security problem.

## What to know

- As long as you trust the certificate, whoever gets its key could read your traffic. Remove the
  certificate in the settings when you no longer need PeekWire.
- Secrets are recognised by their names. One with an unusual name, or in the middle of a text, may
  stay visible. Look at a file before you share it.
- Use PeekWire only for traffic that you are allowed to see.
