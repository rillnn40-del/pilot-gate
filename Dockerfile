# syntax=docker/dockerfile:1

# ==============================================================================
# Stage 1: Build single-bundle React 19 + Vite 8 (Rolldown) SPA
# ==============================================================================
FROM node:20-alpine AS web-builder
WORKDIR /build/web

COPY web/package.json web/package-lock.json ./
RUN npm ci

COPY web/ ./
RUN npm run build

# ==============================================================================
# Stage 2: Compile pure-Rust (`rustls` + `sqlx` + `rust-embed`) single binary
# ==============================================================================
FROM rust:1.100-bookworm AS rust-builder
WORKDIR /build

COPY Cargo.toml Cargo.lock rust-toolchain.toml build.rs ./
COPY migrations ./migrations
COPY src ./src
COPY --from=web-builder /build/web/dist ./web/dist

RUN cargo build --release --locked --bin pilot-gate --features embed-assets \
    && mkdir -p /data-empty

# ==============================================================================
# Stage 3: Minimal non-root Distroless runtime (zero OpenSSL / zero shell)
# ==============================================================================
FROM gcr.io/distroless/cc-debian12:nonroot AS runtime

COPY --from=rust-builder --chown=65532:65532 /data-empty /data
COPY --from=rust-builder /build/target/release/pilot-gate /usr/local/bin/pilot-gate

USER 65532:65532
WORKDIR /data

ENV PILOT_BIND_ADDR=0.0.0.0:8080 \
    PILOT_DATABASE_URL=sqlite:///data/pilot-gate.db?mode=rwc

EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/pilot-gate"]
