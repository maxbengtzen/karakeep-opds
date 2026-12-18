# Security

## Reporting a vulnerability

Please don't open a public issue. Report it privately through GitHub: on the repository's
**Security** tab, choose **Report a vulnerability**.

Fixes are released as a new patch version of the latest release; older versions are not updated.

## What the service protects

- **The feeds and EPUBs** require Basic authentication (`OPDS_USERNAME`/`OPDS_PASSWORD`). Run the
  service behind HTTPS when it is reachable from outside your network.
- **`/api/dashboard`** requires `DASHBOARD_TOKEN` as a bearer token and doesn't exist without it.
- **Fetching article images** only contacts public addresses. The addresses are checked after the
  DNS lookup and on every redirect, so a bookmarked page can't make the service reach into the
  network it runs in (SSRF, DNS rebinding).
- **Article HTML is untrusted.** Only an allowlist of tags reaches the EPUB, without attributes
  except link targets (`http`, `https`, `mailto`) and the images that were fetched. Size and
  nesting depth are bounded.
- **The image** holds a single static binary and runs as an unprivileged user on a read-only file
  system. The dependencies are checked against the RustSec advisory database on every change and
  weekly.

- **Connections are time-limited.** A client gets 30 seconds to send a request's headers, idle
  connections are closed after the same time, and a connection is closed after ten minutes.

Not limited by the service itself: the number of login attempts. Limit them in the reverse proxy if
needed.
