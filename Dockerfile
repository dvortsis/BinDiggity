FROM node:22-bookworm-slim AS ui
WORKDIR /build/frontend
COPY frontend/package*.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

FROM rust:1.99.1-bookworm AS rust
WORKDIR /build
RUN apt-get update && apt-get install -y --no-install-recommends cmake \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY migrations/ migrations/
COPY tests/ tests/
RUN cargo build --locked --release --bin schmooze-app --bin schmooze-media-worker

FROM debian:bookworm-slim
RUN groupadd --gid 10001 schmooze && useradd --uid 10001 --gid 10001 --no-create-home schmooze \
    && install -d -o 10001 -g 10001 -m 0700 /var/lib/schmoozenet/UsenetData
COPY --from=rust /build/target/release/schmooze-app /build/target/release/schmooze-media-worker /app/
COPY --from=ui --chown=0:0 /build/frontend/dist/ /app/dist/
RUN find /app/dist -type d -exec chmod 0755 {} + \
    && find /app/dist -type f -exec chmod 0644 {} +
USER 10001:10001
ENV SCHMOOZE_BIND=0.0.0.0:8080 \
    SCHMOOZE_DATA_ROOT=/var/lib/schmoozenet/UsenetData \
    SCHMOOZE_STATIC_DIR=/app/dist \
    SCHMOOZE_MEDIA_WORKER=/app/schmooze-media-worker \
    SCHMOOZE_MODE=docker
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 CMD ["/app/schmooze-app", "--healthcheck"]
ENTRYPOINT ["/app/schmooze-app"]
