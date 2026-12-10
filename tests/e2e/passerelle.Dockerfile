# Rust gateway image (server/), built as-is for the e2e harness.
# Build context: server/ (see compose.yaml). No file in server/ is modified.
ARG RUST_TAG
ARG RUST_DIGEST
ARG ALPINE_DIGEST

FROM rust:${RUST_TAG}@${RUST_DIGEST} AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p git-acl-gateway

# Runtime: the gateway invokes git (to load permission rules), hence git is installed
# at the same version as the harness upstream server.
FROM alpine@${ALPINE_DIGEST}
ARG APK_GIT
RUN apk add --no-cache "git=${APK_GIT}"
COPY --from=build /src/target/release/git-acl-gateway /usr/local/bin/git-acl-gateway
USER nobody
ENV GITACL_STATE_DIR=/tmp/git-acl
CMD ["git-acl-gateway"]
