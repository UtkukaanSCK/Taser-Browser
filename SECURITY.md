# Security

## Reporting a problem

Please report security problems privately, through GitHub's
[private vulnerability reporting](https://github.com/UtkukaanSCK/Taser-Browser/security/advisories/new),
not in a public issue. Say what you found, how to reproduce it, and which
version (Properties > Details of `taser.exe`, or the release you
installed).

Only the latest release gets fixes.

## What Taser relies on

- Pages render in the Microsoft Edge WebView2 Runtime, which Windows keeps
  up to date; engine bugs belong to Microsoft
  ([MSRC](https://msrc.microsoft.com/)).
- Taser's own interface runs in a separate WebView2 profile that web pages
  and extensions cannot reach, under a strict Content Security Policy.
- Extension packages are checked against their CRX3 signature before they
  are unpacked.

[docs/privacy-and-security.md](docs/privacy-and-security.md) ("Privacy",
"Security indicator and external applications") and
[docs/extensions.md](docs/extensions.md) describe the rest.
