#!/usr/bin/env bash
# A persistent development container for the fnOS build.
#
# The repo is bind-mounted at /work, while one named volume at /cache holds
# everything that should survive container recreation:
#
#   skykeep-fnos-dev-cache:/cache/cargo    CARGO_HOME (registry, git, config)
#   skykeep-fnos-dev-cache:/cache/target   CARGO_TARGET_DIR
#   skykeep-fnos-dev-cache:/cache/npm      npm_config_cache
#   skykeep-fnos-dev-cache:/cache/home     HOME (shell history, git config)
#
# The build target is deliberately NOT the host's target/: artifacts built on
# this Ubuntu host can link against glibc 2.39, which fnOS (glibc 2.36) cannot
# load. Keeping the container's target in this volume prevents that mixing.
#
# Usage:
#   packaging/fnos/dev-container.sh
#   docker exec -it -w /work skykeep-fnos-dev bash
#
# To recreate the container (volumes and caches are kept):
#   docker rm -f skykeep-fnos-dev && packaging/fnos/dev-container.sh
#
# The image defaults to the China mirror build. Override with:
#   SKYKEEP_FNOS_IMAGE=skykeep-fnos-build:debian12 packaging/fnos/dev-container.sh
set -euo pipefail

IMAGE="${SKYKEEP_FNOS_IMAGE:-skykeep-fnos-build:debian12-cn}"
NAME="${SKYKEEP_FNOS_CONTAINER:-skykeep-fnos-dev}"
VOLUME_PREFIX="${SKYKEEP_FNOS_VOLUME_PREFIX:-skykeep-fnos-dev}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OWNER="$(id -u):$(id -g)"

CACHE_VOLUME="${VOLUME_PREFIX}-cache"

if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
  echo "Image $IMAGE is missing; build it first:" >&2
  echo "  docker build -f packaging/fnos/Dockerfile.cn -t $IMAGE packaging/fnos" >&2
  exit 1
fi

if docker container inspect "$NAME" >/dev/null 2>&1; then
  state="$(docker container inspect --format '{{.State.Status}}' "$NAME")"
  if [ "$state" != "running" ]; then
    docker start "$NAME" >/dev/null
    echo "Started existing container $NAME."
  else
    echo "Container $NAME is already running."
  fi
  echo "Repo: $ROOT -> /work"
  echo "Exec: docker exec -it -w /work $NAME bash"
  exit 0
fi

docker volume create "$CACHE_VOLUME" >/dev/null

# One root pass prepares the volume's ownership and seeds Cargo's mirror config.
# Every later process runs as the host user, so files it creates in /work are
# owned by that user too.
docker run --rm --user 0:0 --entrypoint bash \
  -v "$CACHE_VOLUME:/cache" \
  "$IMAGE" -c '
    set -e
    mkdir -p /cache/cargo /cache/cargo/bin /cache/target /cache/npm /cache/home
    if [ ! -f /cache/cargo/config.toml ] && [ -f /usr/local/cargo/config.toml ]; then
      cp /usr/local/cargo/config.toml /cache/cargo/config.toml
    fi
    chown -R '"$OWNER"' /cache
  '

docker run -d --name "$NAME" \
  --init \
  --user "$OWNER" \
  --hostname "$NAME" \
  --workdir /work \
  -e "HOME=/cache/home" \
  -e "PATH=/cache/cargo/bin:/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" \
  -e "CARGO_HOME=/cache/cargo" \
  -e "CARGO_TARGET_DIR=/cache/target" \
  -e "npm_config_cache=/cache/npm" \
  -v "$ROOT:/work" \
  -v "$CACHE_VOLUME:/cache" \
  "$IMAGE" sleep infinity >/dev/null

echo "Created and started $NAME."
echo "Repo: $ROOT -> /work"
echo "Exec: docker exec -it -w /work $NAME bash"
