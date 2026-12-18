# Distributable git-acl image: Rust gateway and native Alpine Git runtime.
# Built from the repository root with `docker build -f dist/Dockerfile -t git-acl .`.

ARG RUST_TAG=1.99.0-alpine3.22
ARG RUST_DIGEST=sha256:c3a5ad77ff2e5ec99fffaf62cb518e61a9dcbd9e1d7526d281a380db0be3bb3b
ARG CARGO_CHEF_VERSION=0.1.78
ARG ALPINE_TAG=3.22
ARG ALPINE_DIGEST=sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f

# Build the gateway as a static musl binary.
FROM --platform=$BUILDPLATFORM rust:${RUST_TAG}@${RUST_DIGEST} AS chef-base
ARG CARGO_CHEF_VERSION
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
    --features "tenant-single,identity-dev,identity-oidc,upstream-github,upstream-local-git" \
    --recipe-path recipe.json
COPY server/ ./
# The public image deliberately omits the private telemetry feature.
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=zig-cache,target=/tmp/zig-cache,sharing=locked \
    if [ -f /etc/cross-env ]; then . /etc/cross-env; fi; \
    cargo build --release --locked -p git-acl-gateway --no-default-features \
    ${RUST_TARGET:+--target "$RUST_TARGET"} \
    --features "tenant-single,identity-dev,identity-oidc,upstream-github,upstream-local-git" \
 && install -D -m 0755 "target/${RUST_TARGET:+$RUST_TARGET/}release/git-acl-gateway" /out/git-acl-gateway \
 && rm -rf /src/target

FROM alpine:${ALPINE_TAG}@${ALPINE_DIGEST}

# Packages and the git user come before the binary, so a gateway change reuses this layer instead
# of downloading the packages again. The `apk upgrade` after the copies still brings every package
# to its latest version at each new binary, as before, and the setuid/setgid sweep runs after it.
RUN apk upgrade --no-cache \
 && apk add --no-cache git tini ca-certificates wget \
 && addgroup -g 2001 git \
 && adduser -D -u 2001 -G git -h /home/git git
COPY --from=build --chmod=0755 /out/git-acl-gateway /usr/local/bin/git-acl-gateway
COPY --chmod=0755 dist/entrypoint.sh /usr/local/bin/entrypoint.sh
RUN apk upgrade --no-cache \
 && find / -xdev -type f -perm /6000 -exec chmod a-s {} + \
 && install -d -o 2001 -g 2001 -m 0700 /cache /tmp/git-acl

LABEL org.opencontainers.image.title="git-acl" \
      org.opencontainers.image.description="Git ACL gateway with native Git runtime"

USER 2001:2001
WORKDIR /home/git
VOLUME ["/cache"]
ENV HOME=/home/git \
    GITACL_CACHE_DIR=/cache \
    GITACL_STATE_DIR=/tmp/git-acl \
    GITACL_UPSTREAM_URL=https://github.com \
    RUST_LOG=info \
    NO_COLOR=1
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s --start-period=20s --retries=3 \
  CMD wget -q -O /dev/null "http://127.0.0.1:${PORT:-8080}/healthz" || exit 1
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
