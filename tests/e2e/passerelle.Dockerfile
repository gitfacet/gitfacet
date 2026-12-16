# Native Alpine gateway image for the e2e harness.
# Build context: server/ (see compose.yaml). No file in server/ is modified.
ARG RUST_TAG
ARG RUST_DIGEST
ARG ALPINE_TAG=3.22
ARG ALPINE_DIGEST

FROM rust:${RUST_TAG}@${RUST_DIGEST} AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p git-acl-gateway

FROM alpine:${ALPINE_TAG}@${ALPINE_DIGEST}
ARG APK_GIT
RUN apk add --no-cache "git=${APK_GIT}"
COPY --from=build /src/target/release/git-acl-gateway /usr/local/bin/git-acl-gateway
ENV GITACL_CACHE_DIR=/tmp/git-acl \
    GITACL_STATE_DIR=/tmp/git-acl
RUN mkdir -p /tmp/git-acl /cache && chmod 0700 /tmp/git-acl && chown nobody:nobody /tmp/git-acl /cache
USER nobody
CMD ["git-acl-gateway"]
