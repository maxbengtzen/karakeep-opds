# Built in the Rust image (musl, statically linked). What runs is only the binary: the root
# certificates (webpki-roots) are embedded in it. The Rust version is pinned to a patch version;
# Dependabot proposes new ones.
FROM rust:1.100.1-alpine AS base
RUN apk add --no-cache musl-dev
WORKDIR /src
# Only the manifests and an empty program, so that the stages below can compile the dependencies in
# a layer of their own: they change less often than the code.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs

# CI builds this target (fmt, clippy and the tests); it isn't part of the image.
FROM base AS test
RUN rustup component add clippy rustfmt
RUN cargo clippy --all-targets --locked && cargo test --locked --no-run
COPY VERSION rustfmt.toml ./
COPY src ./src
COPY testdata ./testdata
RUN touch src/main.rs && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked

FROM base AS build
RUN cargo build --release --locked
COPY VERSION ./
COPY src ./src
RUN touch src/main.rs && cargo build --release --locked && cp target/release/karakeep-opds /karakeep-opds

FROM scratch
LABEL org.opencontainers.image.title="karakeep-opds" \
      org.opencontainers.image.description="Karakeep bookmarks as OPDS catalogs and EPUBs for e-readers" \
      org.opencontainers.image.source="https://github.com/maxbengtzen/karakeep-opds" \
      org.opencontainers.image.licenses="GPL-3.0-or-later"
COPY --from=build /karakeep-opds /karakeep-opds
USER 1000:1000
EXPOSE 8000
HEALTHCHECK --interval=60s --timeout=5s --start-period=5s CMD ["/karakeep-opds", "healthcheck"]
ENTRYPOINT ["/karakeep-opds"]
