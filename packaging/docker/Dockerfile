# Base images are pinned by digest; the tag says what the digest was resolved from.
# To take security updates, resolve the tag again and replace the digest.
FROM node:22-bookworm-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e AS ui
WORKDIR /build/frontend
COPY frontend/package*.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

# Repackages and converts videos for the browser. Only the parts that are needed, LGPL only.
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS ffmpeg
RUN sed -i 's/^Types: deb$/Types: deb deb-src/' /etc/apt/sources.list.d/debian.sources \
    && apt-get update && apt-get install -y --no-install-recommends build-essential dpkg-dev nasm pkg-config libvpx-dev libopus-dev \
    && rm -rf /var/lib/apt/lists/*
COPY packaging/ffmpeg/ /build/
RUN apt-get update && /build/build.sh /out

FROM rust:1.99.1-bookworm@sha256:e6f2cff35d0f309acf8433b4f05878ed77092602c5065cc81801177da0bb3a9c AS rust
WORKDIR /build
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang libclang-dev g++ pkg-config python3 \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY migrations/ migrations/
COPY tests/ tests/
# The commit and its time, which the About page shows:
#   --build-arg BINDIGGITY_BUILD="$(git log -1 --format='%H %cI')"
ARG BINDIGGITY_BUILD=
RUN cargo build --locked --release --bin bindiggity-app --bin bindiggity-media-worker
# Licence notices and an SBOM for exactly what this image contains.
COPY scripts/generate_third_party.py scripts/
COPY --from=ui /build/frontend/package-lock.json frontend/
COPY --from=ui /build/frontend/node_modules/ frontend/node_modules/
COPY --from=ffmpeg /out/licences/ /build/ffmpeg-licences/
RUN python3 scripts/generate_third_party.py --extra /build/ffmpeg-licences/components.json --out /build/third-party

# The same programs as a download for Linux without Docker:
#   docker build -f packaging/docker/Dockerfile --target linux-download --output <folder> .
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS linux-archive
COPY LICENSE packaging/linux/ /package/
COPY --from=rust /build/target/release/bindiggity-app /build/target/release/bindiggity-media-worker /package/
COPY --from=ffmpeg /out/ffmpeg /out/ffprobe /package/
COPY --from=ui /build/frontend/dist/ /package/ui/
COPY --from=rust /build/third-party/ /package/third-party/
COPY --from=ffmpeg /out/licences/ /package/third-party/ffmpeg/
COPY Cargo.toml /
RUN name="BinDiggity-$(sed -n 's/^version = "\(.*\)"/\1/p' /Cargo.toml | head -n 1)-linux-x64" \
    && chmod -R u=rwX,go=rX /package && mv /package "/$name" && mkdir /out \
    && tar -C / --owner=0 --group=0 --numeric-owner --sort=name -czf "/out/$name.tar.gz" "$name"
FROM scratch AS linux-download
COPY --from=linux-archive /out/ /

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
LABEL org.opencontainers.image.source="https://github.com/dvortsis/BinDiggity" \
      org.opencontainers.image.licenses="GPL-3.0-or-later"
RUN groupadd --gid 10001 bindiggity && useradd --uid 10001 --gid 10001 --no-create-home bindiggity \
    && install -d -o 10001 -g 10001 -m 0700 /var/lib/bindiggity/UsenetData /var/lib/bindiggity/UsenetCold
COPY --from=rust /build/target/release/bindiggity-app /build/target/release/bindiggity-media-worker /app/
COPY --from=ui --chown=0:0 /build/frontend/dist/ /app/dist/
COPY LICENSE /app/
COPY --from=rust /build/third-party/ /app/third-party/
COPY --from=ffmpeg /out/ffmpeg /out/ffprobe /app/
COPY --from=ffmpeg /out/licences/ /app/third-party/ffmpeg/
RUN find /app/dist -type d -exec chmod 0755 {} + \
    && find /app/dist -type f -exec chmod 0644 {} +
USER 10001:10001
# SQLite's temporary files can reach gigabytes, and /tmp is in memory in the documented setups.
ENV BINDIGGITY_BIND=0.0.0.0:8080 \
    BINDIGGITY_DATA_ROOT=/var/lib/bindiggity/UsenetData \
    BINDIGGITY_STATIC_DIR=/app/dist \
    BINDIGGITY_MEDIA_WORKER=/app/bindiggity-media-worker \
    BINDIGGITY_MODE=docker \
    SQLITE_TMPDIR=/var/lib/bindiggity/UsenetData
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=15m --retries=3 CMD ["/app/bindiggity-app", "--healthcheck"]
ENTRYPOINT ["/app/bindiggity-app"]
