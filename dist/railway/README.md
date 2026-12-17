# Railway deployment

The Railway service runs the native Alpine Git gateway image. Mount a persistent volume at
`/cache` and set `GITACL_CACHE_DIR=/cache`. Set `GITACL_UPSTREAM_URL` to the upstream Git service,
with `https://github.com` as the default. The container listens on `PORT` and exposes `/healthz`
for liveness and `/ready` for gateway readiness.

The image starts with a read-only root filesystem and drops to UID/GID 2001 before serving requests.
