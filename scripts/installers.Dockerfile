# Builds the Linux packages for scripts/installers.mjs. This is the oldest Ubuntu
# that has WebKitGTK 4.1, so that they work on older systems, too.
FROM ubuntu:22.04
RUN apt-get update -q && apt-get install -qy --no-install-recommends \
      build-essential ca-certificates cmake curl file git imagemagick libayatana-appindicator3-dev \
      librsvg2-dev libssl-dev libwebkit2gtk-4.1-dev libxdo-dev pkg-config wget xauth xdg-utils xvfb \
    && rm -rf /var/lib/apt/lists/*
COPY --from=node:24-slim /usr/local/ /usr/local/
COPY --from=rust:1-slim /usr/local/cargo/ /usr/local/cargo/
COPY --from=rust:1-slim /usr/local/rustup/ /usr/local/rustup/
# Containers have no FUSE, which AppImages use to open themselves.
ENV PATH=/usr/local/cargo/bin:$PATH RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/work/cargo \
    APPIMAGE_EXTRACT_AND_RUN=1
WORKDIR /work/source
