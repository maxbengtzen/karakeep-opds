# Built in the Rust image (musl, statically linked). What runs is only the binary: the root
# certificates (webpki-roots) are embedded in it. The Rust version is pinned to a patch version;
# Dependabot proposes new ones.
FROM rust:1.100.1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
# The dependencies first, in a layer of their own: they change less often than the code.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release --locked && rm -rf src
COPY VERSION rustfmt.toml ./
COPY src ./src
RUN touch src/main.rs && cargo build --release --locked && cp target/release/karakeep-opds /karakeep-opds

# CI builds this target (fmt, clippy and the tests); it isn't part of the image.
FROM build AS test
RUN rustup component add clippy rustfmt
COPY testdata ./testdata
RUN cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked

FROM scratch
COPY --from=build /karakeep-opds /karakeep-opds
USER 1000:1000
EXPOSE 8000
HEALTHCHECK --interval=60s --timeout=5s --start-period=5s CMD ["/karakeep-opds", "healthcheck"]
ENTRYPOINT ["/karakeep-opds"]
