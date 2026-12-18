# Native Alpine gateway image for the e2e harness.
# Build context: server/ (see compose.yaml). No file in server/ is modified.
# BuildKit is required for RUN --mount=type=cache (Docker 23+ default, or DOCKER_BUILDKIT=1).
#
# Same caching as dist/Dockerfile: dependencies are compiled in their own layer (cargo-chef), keyed
# on the Cargo manifests and lock file only, and crates are fetched through the cargo-registry and
# cargo-git cache mounts shared with the dist builds. A change to the gateway's own sources neither
# downloads nor recompiles its dependencies. The build output never stays in a cache mount: target/
# lives in the build layers and the binary is installed to /out.
ARG RUST_TAG
ARG RUST_DIGEST
ARG CARGO_CHEF_VERSION=0.1.78
ARG ALPINE_TAG=3.22
ARG ALPINE_DIGEST

FROM rust:${RUST_TAG}@${RUST_DIGEST} AS chef
ARG CARGO_CHEF_VERSION
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git,sharing=locked \
    apk add --no-cache musl-dev \
 && cargo install --locked "cargo-chef@${CARGO_CHEF_VERSION}"
WORKDIR /src

FROM chef AS plan
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=plan /src/recipe.json recipe.json
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git,sharing=locked \
    cargo chef cook --release --locked -p git-acl-gateway --recipe-path recipe.json
COPY . .
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git,sharing=locked \
    cargo build --release --locked -p git-acl-gateway \
 && install -D -m 0755 target/release/git-acl-gateway /out/git-acl-gateway \
 && rm -rf /src/target

FROM alpine:${ALPINE_TAG}@${ALPINE_DIGEST}
ARG APK_GIT
RUN apk add --no-cache "git=${APK_GIT}"
COPY --from=build /out/git-acl-gateway /usr/local/bin/git-acl-gateway
ENV GITACL_CACHE_DIR=/tmp/git-acl \
    GITACL_STATE_DIR=/tmp/git-acl
RUN mkdir -p /tmp/git-acl /cache && chmod 0700 /tmp/git-acl && chown nobody:nobody /tmp/git-acl /cache
USER nobody
CMD ["git-acl-gateway"]
