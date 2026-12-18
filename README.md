# karakeep-opds

Serves bookmarks from [Karakeep](https://github.com/karakeep-app/karakeep) as OPDS catalogs, so
they can be browsed and downloaded as EPUB on an e-reader (KOReader, Xteink/CrossPoint and others).

A Rust port of [yazdipour/karakeep-opds](https://github.com/yazdipour/karakeep-opds) (Python), with
the same configuration and the same feeds, but an image of about 6 MB instead of 174 MB and a few
MB of memory. See [`testdata/README.md`](testdata/README.md) for the few intentional differences.

## Quick start

1. In Karakeep, create an API key (Settings → API Keys).
2. Put the settings in a file `.env` next to your compose file:

   ```sh
   KARAKEEP_BASE_URL=http://karakeep:3000
   KARAKEEP_API_TOKEN=<the API key>
   OPDS_USERNAME=reader
   OPDS_PASSWORD=<a long random password, e.g. from: openssl rand -hex 24>
   ```

3. Add the service to the compose file and start it (`docker compose up -d`):

   ```yaml
   services:
     karakeep-opds:
       image: ghcr.io/maxbengtzen/karakeep-opds:0.4.2
       restart: unless-stopped
       env_file: .env
       read_only: true
       cap_drop: [ALL]
       security_opt: [no-new-privileges:true]
       ports:
         - "8000:8000"
   ```

   If Karakeep runs in another compose project, `KARAKEEP_BASE_URL` must be an address this
   container can reach (a shared Docker network, or the host's address and Karakeep's port).

4. In the reader, add an OPDS catalog with the URL `http://<host>:8000/opds` and the user name and
   password from step 2. Readers that speak OPDS 2 can use `/opds2` instead.

The image is built for `linux/amd64` and `linux/arm64` (for example a Raspberry Pi 3 or later with
a 64-bit OS, or an Apple silicon Mac); Docker picks the right one. It runs as user 1000:1000 with a
read-only file system, writes nothing to disk and needs no volume. Docker's health check is built
in.

## Endpoints

| Path | What |
|---|---|
| `/opds` | OPDS 1.2 catalog (Atom) |
| `/opds/recent?cursor=…` | Most recent bookmarks, page by page |
| `/opds/search?q=…&cursor=…` | Search |
| `/opds2`, `/opds2/recent`, `/opds2/search` | The same in OPDS 2 (JSON) |
| `/opds/bookmarks/<id>.epub` | The bookmark as an EPUB |
| `/healthz` | Health check (no login) |
| `/api/dashboard` | Summary card for a homepage dashboard (only with `DASHBOARD_TOKEN`) |

Everything except `/healthz` and `/api/dashboard` requires Basic authentication with
`OPDS_USERNAME`/`OPDS_PASSWORD`.

`/api/dashboard` returns a small JSON summary: EPUBs downloaded, feed requests and failed Karakeep
requests in the last 24 hours, and a `status` based on a check of Karakeep every minute (`down` when
Karakeep doesn't respond, `warn` when the token is rejected):

```json
{
  "metrics": [{"k": "epub 24 h", "v": 3}, {"k": "feeds 24 h", "v": 41}, {"k": "errors 24 h", "v": 0}],
  "status": "ok"
}
```

The counters live in memory and start over on restart (`foot` then says how long ago). The route
requires `Authorization: Bearer <DASHBOARD_TOKEN>` and does not exist (404) without the variable.

## Configuration

| Variable | Default | |
|---|---|---|
| `KARAKEEP_BASE_URL` | – | Karakeep's URL, for example `http://karakeep:3000` |
| `KARAKEEP_API_TOKEN` | – | API key from Karakeep (Settings → API Keys) |
| `OPDS_USERNAME`, `OPDS_PASSWORD` | – | The login the reader uses. The user name can't contain `:` |
| `OPDS_PAGE_SIZE` | `50` | Bookmarks per page (1–200) |
| `SERVICE_BASE_URL` | – | Public URL for the links in the feed when behind a proxy. Without it the request's host (and `X-Forwarded-Proto`) is used |
| `KARAKEEP_API_PATH` | `/api/v1` | Path to the API |
| `LISTEN_ADDR` | `:8000` | Address to listen on (`:8000` is every interface) |
| `DASHBOARD_TOKEN` | – | Token for `/api/dashboard`, at least 16 characters (`openssl rand -hex 32`). Without it the route doesn't exist |

A wrong or missing variable stops the service at startup, with every problem listed in one log
line.

## What ends up in the EPUB

- Only link and text bookmarks are listed (not PDFs or other assets).
- The article is the one Karakeep has crawled, cleaned down to plain structure: headings,
  paragraphs, lists, tables, quotes, code, links and images. Scripts, styles and forms are removed.
- The cover image and at most five images from the article are included, each at most 2 MB, and
  only GIF, JPEG and PNG.

## Exposing it to the internet

E-readers can't sign in through an SSO portal, so the service is usually published with only its
own Basic authentication. In that case:

- Put it behind a reverse proxy with HTTPS. Basic authentication sends the password with every
  request, and without TLS anyone on the path can read it. Set `SERVICE_BASE_URL` to the public
  URL, so the links in the feeds point there.
- Use a long random password. There is no limit on login attempts in the service itself; add one
  in the proxy if you want it.
- Connections that don't send a complete request within 30 seconds, or sit idle that long, are
  closed, and no connection stays open longer than ten minutes.
- Leave `DASHBOARD_TOKEN` unset unless you use the dashboard card.

Images in articles are fetched from the internet when an EPUB is built. Only public addresses are
contacted, so a bookmarked page can't make the service reach into your network.

## Troubleshooting

The service logs one line per request and per problem to stdout (`docker compose logs
karakeep-opds`).

| Symptom | Likely cause |
|---|---|
| The container exits at once | A variable is missing or invalid: the log line says which |
| The reader keeps asking for the password | Wrong `OPDS_USERNAME`/`OPDS_PASSWORD`, or a proxy that strips the `Authorization` header |
| `502 Karakeep API request failed` | Karakeep can't be reached at `KARAKEEP_BASE_URL`, or rejects `KARAKEEP_API_TOKEN`. The log line `Karakeep request failed` has the reason |
| Links in the feed point to the wrong host or to `http://` | Set `SERVICE_BASE_URL`, or have the proxy send `X-Forwarded-Proto` and the original `Host` |
| An article has no images | They were larger than 2 MB, in another format (WebP, AVIF, SVG), or the site refused the request |

## Development

`docker build --target test .` runs everything CI runs. See [`CONTRIBUTING.md`](CONTRIBUTING.md),
and [`AGENTS.md`](AGENTS.md) for the rules of the code base. Security problems are reported as
described in [`SECURITY.md`](SECURITY.md).

## License

GPL-3.0-or-later, like the original (see `LICENSE`).
