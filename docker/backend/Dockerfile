FROM rust:1.96.0-bookworm@sha256:5e2214abe154fe26e39f64488952e5c991eeed1d6d6da7cc8381ae83927f0cfc AS builder

WORKDIR /workspace
COPY Cargo.toml Cargo.lock rust-toolchain.toml LICENSE ./
COPY apps ./apps
COPY crates ./crates
RUN cargo build --locked --release -p backend

FROM cgr.dev/chainguard/wolfi-base:latest@sha256:08fde33c72c0d405d41a7176291e445d12572ce9adc8fe494aa0be6e92f826a5 AS runtime

RUN apk upgrade --no-cache \
    && apk add --no-cache ca-certificates libssl3 libcrypto3 zstd

COPY --from=builder /workspace/target/release/backend /usr/local/bin/pdf-editor-backend

USER 65532:65532
EXPOSE 8080
ENV APP_HOST=0.0.0.0 \
    APP_PORT=8080 \
    RUST_LOG=backend=info

HEALTHCHECK --interval=15s --timeout=3s --start-period=5s --retries=3 \
    CMD ["/usr/local/bin/pdf-editor-backend", "healthcheck"]

ENTRYPOINT ["/usr/local/bin/pdf-editor-backend"]
