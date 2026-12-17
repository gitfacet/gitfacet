# Distributable git-acl image: Rust gateway (server/) + hardened josh-proxy in a single
# PRIVATE image (private GHCR, never public). Built from the repository root:
#   docker build -f dist/Dockerfile -t git-acl .
# Two modes, selected by dist/entrypoint.sh:
#   - all-in-one (default): josh-proxy and the gateway in the same container;
#   - composed: GITACL_JOSH_URL points to an external josh-proxy, only the gateway runs.
# Versions: dist/versions.env (same values as tests/phase0 and tests/e2e).

ARG RUST_TAG=1.91.1-alpine3.22
ARG RUST_DIGEST=sha256:8efbfb788786eeb127adc581394349c5fb567712156e0f8c2e499acadbc23756
ARG CARGO_CHEF_VERSION=0.1.78
ARG JOSH_TAG=r26.08.28
ARG JOSH_DIGEST=sha256:3c4fa03fffcd1578d613660889bf1ea8f59388a38b8301b1fba82f786d6b5a4b

# --- Build: musl binary compatible with the josh image's Alpine base. ---
# Dependencies are compiled in their own layer (cargo-chef), keyed on the Cargo manifests and
# lock file only: a change to the gateway's own sources reuses it and recompiles only the
# workspace crates. Same flags in both steps (--release --locked -p), so the final binary is
# the one a single `cargo build` gives.
FROM --platform=$BUILDPLATFORM rust:${RUST_TAG}@${RUST_DIGEST} AS chef-base
ARG CARGO_CHEF_VERSION
# Build stages only (never in the final image): musl headers for ring, pinned cargo-chef.
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git,sharing=locked \
    apk add --no-cache musl-dev \
 && cargo install --locked "cargo-chef@${CARGO_CHEF_VERSION}"

FROM chef-base AS chef
ARG BUILDARCH TARGETARCH
RUN if [ -n "$BUILDARCH" ] && [ -n "$TARGETARCH" ] && [ "$BUILDARCH" != "$TARGETARCH" ]; then \
      apk add --no-cache zig; \
      case "$TARGETARCH" in \
        amd64) rust_target=x86_64-unknown-linux-musl; zig_target=x86_64-linux-musl ;; \
        arm64) rust_target=aarch64-unknown-linux-musl; zig_target=aarch64-linux-musl ;; \
        *) echo "unsupported TARGETARCH: $TARGETARCH" >&2; exit 1 ;; \
      esac; \
      rustup target add "$rust_target"; \
      printf '#!/bin/sh\nn=$#\nwhile [ "$n" -gt 0 ]; do\n  arg=$1\n  shift\n  n=$((n - 1))\n  case "$arg" in\n    --target=*) ;;\n    *) set -- "$@" "$arg" ;;\n  esac\ndone\nexec zig cc -target %s "$@"\n' "$zig_target" > /usr/local/bin/cross-cc; \
      printf '#!/bin/sh\nexec zig ar "$@"\n' > /usr/local/bin/cross-ar; \
      chmod +x /usr/local/bin/cross-cc /usr/local/bin/cross-ar; \
      target_key=$(printf '%s' "$rust_target" | tr '-' '_'); \
      target_upper=$(printf '%s' "$target_key" | tr '[:lower:]' '[:upper:]'); \
      { \
        printf 'export RUST_TARGET=%s\n' "$rust_target"; \
        printf 'export CC_%s=/usr/local/bin/cross-cc\n' "$target_key"; \
        printf 'export AR_%s=/usr/local/bin/cross-ar\n' "$target_key"; \
        printf 'export CARGO_TARGET_%s_LINKER=/usr/local/bin/cross-cc\n' "$target_upper"; \
        printf 'export CARGO_TARGET_%s_RUSTFLAGS=%s\n' "$target_upper" '"-C link-self-contained=no -C target-feature=+crt-static"'; \
        printf 'export ZIG_GLOBAL_CACHE_DIR=/tmp/zig-cache\n'; \
      } > /etc/cross-env; \
    fi
WORKDIR /src

FROM chef AS plan
COPY server/ ./
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=plan /src/recipe.json recipe.json
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=zig-cache,target=/tmp/zig-cache,sharing=locked \
    if [ -f /etc/cross-env ]; then . /etc/cross-env; fi; \
    cargo chef cook --release --locked -p git-acl-gateway --no-default-features \
    ${RUST_TARGET:+--target "$RUST_TARGET"} \
    --features "tenant-single,policy-josh,josh-pool,identity-dev,identity-oidc,upstream-github,upstream-local-git" \
    --recipe-path recipe.json
COPY server/ ./
# The public image deliberately omits the gateway's private `telemetry` feature.
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=zig-cache,target=/tmp/zig-cache,sharing=locked \
    if [ -f /etc/cross-env ]; then . /etc/cross-env; fi; \
    cargo build --release --locked -p git-acl-gateway --no-default-features \
    ${RUST_TARGET:+--target "$RUST_TARGET"} \
    --features "tenant-single,policy-josh,josh-pool,identity-dev,identity-oidc,upstream-github,upstream-local-git" \
 && install -D -m 0755 "target/${RUST_TARGET:+$RUST_TARGET/}release/git-acl-gateway" /out/git-acl-gateway \
 && rm -rf /src/target

# --- Runtime: official josh-proxy image (Alpine 3.22, git 2.50 in /opt/git-install/bin,
# already in PATH; non-root user git, UID/GID 2001). The gateway starts josh-proxy through
# JoshPool, so the image's s6 supervisor is not used. ---
FROM joshproject/josh-proxy:${JOSH_TAG}@${JOSH_DIGEST}

COPY --from=build --chmod=0755 /out/git-acl-gateway /usr/local/bin/git-acl-gateway
COPY --chmod=0755 dist/entrypoint.sh /usr/local/bin/entrypoint.sh
# Upgrade Alpine packages in the josh image (CVEs fixed since its release, security-image gate);
# tini as PID 1 reaps orphaned git/exec child processes; strip all setuid/setgid bits (SEC-23);
# create private working directories.
RUN apk upgrade --no-cache \
 && apk add --no-cache 'busybox>=1.37.0-r22' tini \
 && find / -xdev -type f -perm /6000 -exec chmod a-s {} + \
 && install -d -o 2001 -g 2001 -m 0700 /tmp/git-acl /tmp/josh-data

LABEL org.opencontainers.image.title="git-acl" \
      org.opencontainers.image.description="git-acl gateway + hardened josh-proxy (private image)"

# Non-root git user from the josh image, numeric (verifiable without /etc/passwd).
USER 2001:2001
WORKDIR /home/git
# RUST_LOG applies to both the gateway and josh-proxy (which defaults to TRACE otherwise).
ENV HOME=/home/git \
    GITACL_STATE_DIR=/tmp/git-acl \
    JOSH_POOL_CACHE_DIR=/tmp/josh-data \
    JOSH_POOL_MAX_WORKERS=1 \
    JOSH_PROXY_BIN=/usr/bin/josh-proxy \
    JOSH_REMOTE=https://github.com \
    RUST_LOG=info \
    NO_COLOR=1
EXPOSE 8080
# Liveness only (/healthz): a failing josh must not trigger a restart loop.
HEALTHCHECK --interval=30s --timeout=3s --start-period=20s --retries=3 \
  CMD wget -q -O /dev/null "http://127.0.0.1:${PORT:-8080}/healthz" || exit 1
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
