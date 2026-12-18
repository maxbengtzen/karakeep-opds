# Changelog

All changes noticeable to whoever runs the service. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/). How a version is released is described in
[AGENTS.md](AGENTS.md).

## [Unreleased]

## [0.4.2] - 2026-12-18

### Added

- The image is also built for `linux/arm64` (Raspberry Pi 3 and later with a 64-bit OS, Apple
  silicon, Arm servers). The same tag works on both; Docker picks the right platform.

### Changed

- The article is parsed once instead of twice when an EPUB is built, and only the attributes that
  are used are kept in memory.
- At most four EPUBs are built at the same time; further downloads wait their turn. This bounds
  the memory a burst of downloads can use.
- A bug while building an EPUB answers that request with 500 and is logged, instead of stopping
  the service.
- `OPDS_USERNAME` with a `:` is rejected at startup (such a user could never log in).
- Every response has `X-Content-Type-Options: nosniff`.
- Connections are closed when the headers of a request haven't arrived within 30 seconds, after 30
  seconds idle, and after ten minutes in all. At shutdown, requests in progress get ten seconds to
  finish (as before).
- rustls 0.23.49, tokio 1.54.2, zip 9.10.0 and other dependency updates.
- The README has a quick start, advice for exposing the service and a troubleshooting table.

### Security

- An article with extremely deep nesting could stop the service (stack overflow) or keep it busy
  for minutes. Parsing now stops at 512 levels, like browsers do, and what follows is left out.
- A page with a very long run of misplaced elements in a table could keep the service busy for a
  long time.
- A client could hold connections open forever by never finishing its request.
- Image fetching also refuses a few more reserved address ranges (deprecated IPv4-compatible and
  site-local IPv6 addresses, 6to4 relays, documentation and segment-routing ranges).
- Comparing the login no longer reveals the length of the user name or password through timing.
- The published image carries an SBOM and build provenance, and the build's actions are pinned to
  exact commits.

## [0.4.1] - 2026-12-15

### Changed

- serde 1.0.230 (1.0.229 was yanked).
- The EPUB's ZIP container is written with the `zip` crate. The files in it are unchanged, but
  the compressed bytes differ.

## [0.4.0] - 2026-12-07

### Changed

- Rewritten in Rust. The configuration, the OPDS feeds and the EPUBs are the same as before
  (compared against 0.3.1 on all feeds and about 500 real bookmarks). The image is about 6 MB
  instead of 8 MB, the service uses about 4 MB of memory instead of about 22 MB, and EPUBs with
  many images are built about twice as fast.
- The EPUB's ZIP entries are written without data descriptors or extra fields. The files in it
  are unchanged.

## [0.3.1] - 2026-11-27

### Changed
- golang.org/x/net 0.63.0, with x/crypto 0.59, x/sys 0.50 and x/text 0.44.

## [0.3.0] - 2026-11-26

### Changed

- All runtime text is now in English: log messages, configuration errors and the
  `/api/dashboard` card (metrics `epub 24 h`, `feeds 24 h`, `errors 24 h`, and the status messages
  and footer). The JSON fields are unchanged.

## [0.2.0] - 2026-11-16

### Added

- `GET /api/dashboard` for a homepage dashboard: EPUBs downloaded, feed requests and errors in the
  last 24 hours, and whether Karakeep responds (checked every minute). Requires the new, optional
  `DASHBOARD_TOKEN` as a bearer token; without it the route doesn't exist.

## [0.1.0] - 2026-11-12

### Added

- First version: Go port of [yazdipour/karakeep-opds](https://github.com/yazdipour/karakeep-opds)
  0.0.3 with the same environment variables, port (8000) and paths (`/opds`, `/opds2`, `/healthz`,
  `/opds/bookmarks/<id>.epub`). The OPDS feeds are byte for byte the same as the original's.
- `karakeep-opds healthcheck` for Docker's health check (included in the image).
- `LISTEN_ADDR` (default `:8000`).

### Changed

- Image of about 8 MB (the original is 174 MB) and around 10–20 MB of memory.
- The EPUBs' HTML is cleaned directly instead of via Markdown: no Markdown leftovers, the page
  title no longer ends up in the text, images with only `srcset` are shown, and text notes keep
  their paragraphs.
- The article's images are fetched concurrently, so EPUBs are built faster.
- A wrong password answers with `WWW-Authenticate: Basic`, so the reader prompts again.
- A bookmark that doesn't exist gives 404 instead of 502.

### Fixed

- The catalog's search link (`/opds/search?q=`) gave 502, since Karakeep doesn't accept an empty
  search. It now gives an empty list.

### Security

- Images are only fetched from public addresses, and the address is checked when the connection
  is opened (which also protects against DNS rebinding). Internal networks such as CGNAT
  (`100.64.0.0/10`) are blocked too.
