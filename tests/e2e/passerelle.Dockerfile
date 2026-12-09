# Image de la passerelle Rust d'Étienne (server/), construite telle quelle pour le banc e2e.
# Contexte de construction : server/ (voir compose.yaml). Aucun fichier de server/ n'est modifié.
ARG RUST_TAG
ARG RUST_DIGEST
ARG ALPINE_DIGEST

FROM rust:${RUST_TAG}@${RUST_DIGEST} AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p git-acl-gateway

# Exécution : la passerelle appelle le programme git (chargement des règles), d'où git,
# à la même version que le serveur amont du banc.
FROM alpine@${ALPINE_DIGEST}
ARG APK_GIT
RUN apk add --no-cache "git=${APK_GIT}"
COPY --from=build /src/target/release/git-acl-gateway /usr/local/bin/git-acl-gateway
USER nobody
ENV GITACL_STATE_DIR=/tmp/git-acl
CMD ["git-acl-gateway"]
