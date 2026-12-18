# Contributing

Bug reports and pull requests are welcome. For a larger change, open an issue first, so we can
agree on the direction before you spend time on it.

## Building and testing

You only need Docker, on amd64 or arm64. This runs what CI runs (formatting, clippy with warnings as errors, and the
tests), with the pinned Rust version:

```sh
docker build --target test .
```

With Rust installed (the version in the `Dockerfile`), the same is:

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

`cargo deny check` (advisories, licenses, sources) runs in CI as well.

To try it against a Karakeep instance, build the image with `docker build -t karakeep-opds:test .`
and run it with the variables from the README.

## What a change needs

- **Tests.** The tests run against a fake Karakeep with invented bookmarks (`testdata/`, described
  in `testdata/README.md`). Never add real bookmarks, tokens or host names.
- **The feeds stay byte for byte the same** as the Python original's. The golden tests check that.
  A deliberate difference is listed in `known_diffs` in `src/golden_tests.rs` and in
  `testdata/README.md`. If the EPUB chapter changes on purpose, update the snapshot with
  `UPDATE_GOLDEN=1 cargo test golden` and include the diff.
- **A line in `CHANGELOG.md`** under `## [Unreleased]`, written for whoever runs the service, in
  the same commit as the change.
- **Commit subjects in [Conventional Commits](https://www.conventionalcommits.org/) form**, in
  English: `fix: …`, `feat: …`, `docs: …`, `refactor: …`, `test: …`, `chore: …`.
- **A new dependency needs a reason.** Prefer a well-known, maintained crate to code of our own
  for parsers, protocols and formats, but only pure Rust (the binary is static), and
  `cargo deny check` must pass.

The rest of the rules (what must never be in the repository, how image fetching is protected, how
versions are chosen and released) are in [`AGENTS.md`](AGENTS.md). It is addressed to coding
assistants, but applies to everyone.

## Where things are

| | |
|---|---|
| `src/http.rs` | Serving the connections, with time limits |
| `src/server.rs` | Routing, authentication and the handlers |
| `src/karakeep.rs` | The client for Karakeep's API, and bookmarks turned into feed items |
| `src/opds.rs` | OPDS 1.2 (Atom) and OPDS 2 (JSON) |
| `src/epub.rs`, `src/dom.rs`, `src/sanitize.rs` | The EPUB, and parsing and cleaning the article HTML |
| `src/images.rs` | Fetching article images without reaching internal addresses |
| `src/text.rs`, `time.rs`, `json.rs`, `urlenc.rs`, `mime.rs` | Helpers that reproduce how the original formatted text, dates, JSON, URLs and media types |

## License

By contributing you agree that your contribution is licensed under GPL-3.0-or-later, like the
rest of the project.
