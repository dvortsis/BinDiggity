FROM rust:1.99.1-bookworm AS builder
WORKDIR /src
COPY . .
RUN cargo build --workspace --release

FROM debian:bookworm-slim AS runtime
RUN groupadd -r -g 10001 schmooze \
    && useradd -r -u 10001 -g schmooze -d /var/lib/schmoozenet -s /usr/sbin/nologin schmooze \
    && mkdir -p /var/lib/schmoozenet/UsenetData \
    && chown -R 10001:10001 /var/lib/schmoozenet
COPY --from=builder /src/target/release/schmooze-media-worker /usr/local/bin/schmooze-media-worker
USER 10001:10001
WORKDIR /var/lib/schmoozenet
ENTRYPOINT ["/usr/local/bin/schmooze-media-worker"]
