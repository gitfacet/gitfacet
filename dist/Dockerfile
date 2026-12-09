# Image distribuable de git-acl : passerelle Rust (server/) + josh-proxy durci, dans une seule
# image PRIVÉE (GHCR privé, jamais publique). Construite depuis la racine du dépôt :
#   docker build -f dist/Dockerfile -t git-acl .
# Deux modes, choisis par dist/entrypoint.sh :
#   - tout-en-un (défaut) : josh-proxy et la passerelle dans le même conteneur ;
#   - composé : GITACL_JOSH_URL pointe vers un josh-proxy externe, seule la passerelle tourne.
# Versions : dist/versions.env (mêmes valeurs que les bancs tests/phase0 et tests/e2e).

ARG RUST_TAG=1.91.1-alpine3.22
ARG RUST_DIGEST=sha256:8efbfb788786eeb127adc581394349c5fb567712156e0f8c2e499acadbc23756
ARG JOSH_TAG=r26.08.28
ARG JOSH_DIGEST=sha256:3c4fa03fffcd1578d613660889bf1ea8f59388a38b8301b1fba82f786d6b5a4b

# --- Construction : binaire musl statique-compatible avec l'Alpine de l'image josh. ---
FROM rust:${RUST_TAG}@${RUST_DIGEST} AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY server/ ./
RUN cargo build --release --locked -p git-acl-gateway

# --- Exécution : image josh-proxy officielle (Alpine 3.22, git 2.50 dans /opt/git-install/bin,
# déjà dans PATH ; utilisateur non-root git, UID/GID 2001). On n'utilise pas son superviseur
# s6 (/init, lancé en root) : entrypoint.sh démarre josh-proxy directement en tant que git. ---
FROM joshproject/josh-proxy:${JOSH_TAG}@${JOSH_DIGEST}

COPY --from=build /src/target/release/git-acl-gateway /usr/local/bin/git-acl-gateway
COPY dist/entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod 0755 /usr/local/bin/git-acl-gateway /usr/local/bin/entrypoint.sh \
 && install -d -o git -g git -m 0750 /tmp/git-acl /tmp/josh-data

LABEL org.opencontainers.image.title="git-acl" \
      org.opencontainers.image.description="Passerelle git-acl + josh-proxy durci (image privée)"

USER git
WORKDIR /home/git
# RUST_LOG vaut pour la passerelle et pour josh-proxy (qui, sans elle, journalise tout en TRACE).
ENV HOME=/home/git \
    GITACL_STATE_DIR=/tmp/git-acl \
    RUST_LOG=info \
    NO_COLOR=1
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
