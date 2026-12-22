FROM node:22-bookworm-slim AS ui
WORKDIR /build/frontend
COPY frontend/package*.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

FROM rust:1.99.1-bookworm AS rust
WORKDIR /build
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang libclang-dev g++ pkg-config \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY migrations/ migrations/
COPY tests/ tests/
RUN cargo build --locked --release --bin bindiggity-app --bin bindiggity-media-worker

FROM debian:bookworm-slim
RUN groupadd --gid 10001 bindiggity && useradd --uid 10001 --gid 10001 --no-create-home bindiggity \
    && install -d -o 10001 -g 10001 -m 0700 /var/lib/bindiggity/UsenetData /var/lib/bindiggity/UsenetCold
COPY --from=rust /build/target/release/bindiggity-app /build/target/release/bindiggity-media-worker /app/
COPY --from=ui --chown=0:0 /build/frontend/dist/ /app/dist/
RUN find /app/dist -type d -exec chmod 0755 {} + \
    && find /app/dist -type f -exec chmod 0644 {} +
USER 10001:10001
ENV BINDIGGITY_BIND=0.0.0.0:8080 \
    BINDIGGITY_DATA_ROOT=/var/lib/bindiggity/UsenetData \
    BINDIGGITY_STATIC_DIR=/app/dist \
    BINDIGGITY_MEDIA_WORKER=/app/bindiggity-media-worker \
    BINDIGGITY_MODE=docker
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 CMD ["/app/bindiggity-app", "--healthcheck"]
ENTRYPOINT ["/app/bindiggity-app"]
