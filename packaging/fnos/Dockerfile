# Skykeep's fnOS build environment.
#
# fnOS 1.2.1202 is Debian 12 (bookworm) with glibc 2.36. Skykeep's desktop Linux
# packages are built on glibc 2.39, so a fnOS binary must be built here instead,
# against bookworm's ABI. The base image is pinned to Debian 12.11, the fnOS base
# release; its glibc is 2.36-9+deb12u10, older than the NAS's 2.36-9+deb12u13.
#
# Build (x86_64 only, the architecture the fnOS package targets):
#   docker build -t skykeep-fnos-build:debian12 packaging/fnos
#   docker run --rm -v "$PWD:/work" -w /work skykeep-fnos-build:debian12 <command>
#
# This image carries build tools and the headless engine's native dependencies.
# It has no webkit2gtk/GTK: the Tauri desktop app is not built for fnOS. It has
# no libheif-dev either: Debian 12 ships libheif 1.15.1, below the 1.17 that
# quince-media's HEIC feature requires, so the fnOS service must use
# quince-media with default-features = false until HEIC is bundled or dropped.
FROM --platform=linux/amd64 debian:12.11-slim@sha256:b1a741487078b369e78119849663d7f1a5341ef2768798f7b7406c4240f86aef

ARG RUST_VERSION=1.98.1
ARG NODE_VERSION=24.20.0
# SHA-256 of node-v24.20.0-linux-x64.tar.xz (nodejs.org/dist/v24.20.0/SHASUMS256.txt).
ARG NODE_SHA256=2f2c0da162318f0de47665410c7c8c2ed3d36c8f3105de4bbc61176c70a7cbf2

ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH \
    npm_config_update_notifier=false

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl git xz-utils \
      build-essential pkg-config \
      libdbus-1-dev \
      libglib2.0-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
      gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav \
      gstreamer1.0-tools \
      libfuse3-dev \
 && rm -rf /var/lib/apt/lists/*

# Rust: the workspace pins 1.98.1 in rust-toolchain.toml.
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
  | sh -s -- -y --no-modify-path --profile minimal --default-toolchain "${RUST_VERSION}" \
 && rustup component add rustfmt clippy \
 && rustc --version && cargo --version

# Node: only for building the Vite frontend; not needed on the NAS at runtime.
RUN set -eux; \
    curl -fsSLo /tmp/node.tar.xz \
      "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-x64.tar.xz"; \
    echo "${NODE_SHA256}  /tmp/node.tar.xz" | sha256sum -c -; \
    tar -xJf /tmp/node.tar.xz -C /usr/local --strip-components=1 --no-same-owner; \
    rm /tmp/node.tar.xz; \
    node --version; npm --version

# fnOS's official .fpk packager (statically linked x86_64 binary).
ARG FNPACK_VERSION=1.3.4
# SHA-256 of fnpack-1.3.4-linux-amd64 (static2.fnnas.com/fnpack/).
ARG FNPACK_SHA256=f1c8579c161b4dea79cbe193343a32a52b238a77312c73ade7672880408a0269
RUN set -eux; \
    curl -fsSLo /tmp/fnpack \
      "https://static2.fnnas.com/fnpack/fnpack-${FNPACK_VERSION}-linux-amd64"; \
    echo "${FNPACK_SHA256}  /tmp/fnpack" | sha256sum -c -; \
    install -m 0755 /tmp/fnpack /usr/local/bin/fnpack; \
    rm /tmp/fnpack; \
    fnpack --help | head -2

WORKDIR /work
