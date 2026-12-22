ARG ALPINE_TAG=3.22
ARG ALPINE_DIGEST=sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f
FROM alpine:${ALPINE_TAG}@${ALPINE_DIGEST}
RUN apk add --no-cache \
    bash=5.2.37-r0 \
    ca-certificates=20261020-r0 \
    coreutils=9.7-r1 \
    curl=8.14.1-r4 \
    git=2.49.1-r0 \
    jq=1.8.2-r0 \
    python3=3.12.16-r0 \
    && adduser -D -u 10001 runner
COPY --chmod=0555 entrypoint.sh /usr/local/bin/gitfacet-run
USER 10001:10001
WORKDIR /home/runner
ENTRYPOINT ["/bin/bash", "-p", "/usr/local/bin/gitfacet-run"]
