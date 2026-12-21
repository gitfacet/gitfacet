FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    bash git curl jq ca-certificates coreutils python3 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 10001 runner
COPY --chmod=0555 entrypoint.sh /usr/local/bin/gitfacet-run
USER 10001:10001
WORKDIR /home/runner
ENTRYPOINT ["/bin/bash", "-p", "/usr/local/bin/gitfacet-run"]
