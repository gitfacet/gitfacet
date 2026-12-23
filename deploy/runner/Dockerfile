# syntax=docker/dockerfile:1
# GitFacet self-hosted runner. Build from the repository root:
#   docker build -f deploy/runner/Dockerfile -t gfct-runner runner
#   docker build -f deploy/runner/Dockerfile --target docker -t gfct-runner:docker runner
#
# The default target runs jobs inside this container (sandbox-shell, single-use pods). Derive from it
# to add build tools. The `docker` target adds the Docker client for the docker executor.
# Version pins match dist/versions.env.
ARG RUST_TAG=1.99.0-alpine3.22
ARG RUST_DIGEST=sha256:c3a5ad77ff2e5ec99fffaf62cb518e61a9dcbd9e1d7526d281a380db0be3bb3b
ARG ALPINE_TAG=3.22
ARG ALPINE_DIGEST=sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f

FROM rust:${RUST_TAG}@${RUST_DIGEST} AS build
RUN apk add --no-cache build-base
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked && install -D -m 0755 target/release/gfct-runner /out/gfct-runner

FROM alpine:${ALPINE_TAG}@${ALPINE_DIGEST} AS base
RUN apk add --no-cache bash ca-certificates coreutils git tini \
 && addgroup -S -g 10001 runner \
 && adduser -S -D -u 10001 -G runner -h /home/runner runner
COPY --from=build /out/gfct-runner /usr/local/bin/gfct-runner
USER 10001:10001
# tini reaps processes that jobs leave behind.
ENTRYPOINT ["/sbin/tini", "--", "gfct-runner"]
CMD ["run"]

FROM base AS docker
USER root
RUN apk add --no-cache docker-cli
USER 10001:10001

FROM base AS shell
# No container client here: the default docker executor could not start.
CMD ["run", "--executor", "sandbox-shell"]
