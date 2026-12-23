# syntax=docker/dockerfile:1.29.0@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183

ARG RUNNER=""

FROM debian:13.8-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS builder

RUN apt-get update && \
    apt-get install -y --no-install-recommends build-essential ca-certificates curl git && \
    rm -rf /var/lib/apt/lists/*

ENV MISE_AUTO_INSTALL="0"
ENV MISE_CACHE_DIR="/mise/cache"
ENV MISE_CONFIG_DIR="/mise"
ENV MISE_DATA_DIR="/mise"
ENV MISE_LOCKED="1"
ENV MISE_TRUSTED_CONFIG_PATHS="/app"
ENV PATH="/mise/shims:$PATH"

COPY --from=ghcr.io/jdx/mise:2026.12.14@sha256:68ceb7211167d149314203a33d18f004085412d61b0187b2923b564b43586ea7 /usr/local/bin/mise /usr/local/bin/mise

WORKDIR /app

COPY .config/mise.toml .config/mise.lock .config/
COPY --parents crates/mise.toml frontend/mise.toml runners/*/mise.toml ./

RUN --mount=type=cache,target=/mise/cache \
    mise install core:rust core:node aqua:pnpm/pnpm

COPY frontend/.npmrc frontend/package.json frontend/pnpm-lock.yaml frontend/pnpm-workspace.yaml frontend/

RUN --mount=type=cache,target=/pnpm/store \
    mise exec -- pnpm --dir frontend install --frozen-lockfile --store-dir /pnpm/store

COPY frontend/ frontend/
RUN mise run //frontend:build

COPY crates/ crates/
COPY runners/ runners/

ARG RUNNER
RUN --mount=type=cache,target=/cargo \
    --mount=type=cache,id=trakkin-mappings${RUNNER:+-runner-}${RUNNER},target=/target,sharing=locked <<'BUILD'
set -eu
dir=crates
package=trakkin-mappings-cli
binary=trakkin-mappings
if [ -n "$RUNNER" ]; then
    case "$RUNNER" in
        [!a-zA-Z0-9]*|*[!a-zA-Z0-9._-]*) echo "Invalid runner ID: $RUNNER" >&2; exit 1 ;;
    esac
    dir="runners/$RUNNER"
    if [ -L "$dir" ] || [ ! -d "$dir" ] || [ ! -f "$dir/Cargo.toml" ]; then
        echo "Expected a runner project at $dir/Cargo.toml" >&2
        exit 1
    fi
    package="trakkin-mappings-$RUNNER"
    binary="$package"
fi
mise exec -- env CARGO_HOME=/cargo cargo build --locked --release --manifest-path "$dir/Cargo.toml" --package "$package" --features trakkin-mappings-cli/bundled --bin "$binary" --target-dir /target
install -D -m 755 "/target/release/$binary" /rootfs/usr/local/bin/trakkin-mappings
if [ -d "$dir/discovery" ]; then
    mkdir -p /rootfs/usr/share/trakkin-mappings
    cp -R "$dir/discovery" /rootfs/usr/share/trakkin-mappings/
fi
BUILD

FROM debian:13.8-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS cli

ARG TRAKKIN_MAPPINGS_UID=65532
ARG TRAKKIN_MAPPINGS_GID=65532

RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates git libgcc-s1 && \
    rm -rf /var/lib/apt/lists/* && \
    groupadd --gid "${TRAKKIN_MAPPINGS_GID}" trakkin-mappings && \
    useradd --uid "${TRAKKIN_MAPPINGS_UID}" --gid "${TRAKKIN_MAPPINGS_GID}" --home-dir /config --no-create-home --no-log-init --shell /usr/sbin/nologin trakkin-mappings && \
    install -d -o "${TRAKKIN_MAPPINGS_UID}" -g "${TRAKKIN_MAPPINGS_GID}" -m 0700 /config

COPY --from=builder /rootfs/ /
COPY LICENSE /usr/share/doc/trakkin-mappings/LICENSE

ENV HOME=/config
ENV LANG=C.UTF-8
ENV TRAKKIN_MAPPINGS_WEB_BIND=0.0.0.0:8888
ENV TRAKKIN_MAPPINGS_CORPUS_CACHE=/config/corpus

WORKDIR /config

USER ${TRAKKIN_MAPPINGS_UID}:${TRAKKIN_MAPPINGS_GID}

VOLUME ["/config"]

EXPOSE 8888

ENTRYPOINT ["trakkin-mappings"]

CMD ["--help"]

FROM cli AS cli-runner

ARG RUNNER
ENV TRAKKIN_MAPPINGS_RULES=/usr/share/trakkin-mappings/discovery

HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --retries=3 CMD ["trakkin-mappings", "healthcheck"]

CMD ["serve"]

FROM cli${RUNNER:+-runner} AS final
