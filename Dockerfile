# syntax=docker/dockerfile:1
# ── Stage 1: build backend + WASM frontend (all Rust, no npm) ────────────────
FROM rust:1.85-bookworm AS builder

RUN rustup target add wasm32-unknown-unknown

# Pre-built wasm-bindgen CLI matching the version pinned in Cargo.lock.
# (Installed as a prebuilt binary to keep image builds fast.)
ARG WASM_BINDGEN_VERSION=0.2.131
RUN curl -fsSL "https://github.com/rustwasm/wasm-bindgen/releases/download/${WASM_BINDGEN_VERSION}/wasm-bindgen-${WASM_BINDGEN_VERSION}-x86_64-unknown-linux-musl.tar.gz" \
    | tar -xz -C /tmp \
    && mv "/tmp/wasm-bindgen-${WASM_BINDGEN_VERSION}-x86_64-unknown-linux-musl/wasm-bindgen" /usr/local/bin/ \
    && wasm-bindgen --version

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY backend ./backend
COPY frontend ./frontend
COPY scripts ./scripts

# Build the WASM bundle first (produces frontend/dist), then the server binary.
RUN bash scripts/build_frontend.sh \
    && cargo build --release --locked -p orbicrew-server --bin orbicrew

# ── Stage 2: minimal runtime image ───────────────────────────────────────────
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 10001 orbicrew

WORKDIR /app
COPY --from=builder /src/target/release/orbicrew /usr/local/bin/orbicrew
COPY --from=builder /src/frontend/dist ./frontend/dist

ENV ORBICREW_DATA_DIR=/data \
    ORBICREW_WORKSPACE_ROOT=/data/workspaces \
    ORBICREW_PLUGINS_DIR=/data/plugins \
    ORBICREW_FRONTEND_DIST=/app/frontend/dist \
    ORBICREW_HOST=0.0.0.0 \
    ORBICREW_PORT=8000 \
    RUST_LOG=orbicrew_server=info,tower_http=warn

RUN mkdir -p /data/workspaces /data/plugins && chown -R orbicrew:orbicrew /data /app
USER orbicrew

VOLUME ["/data"]
EXPOSE 8000

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8000/api/health || exit 1

ENTRYPOINT ["orbicrew"]
