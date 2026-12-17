# GitFacet SaaS image

The SaaS image runs the multi-tenant `gitfacet-saas` gateway with native Alpine Git. A Railway
volume is mounted at `/cache`, where the gateway stores its `main.git` and `facets.git` data.

## Runtime contract

| Item | Value |
| --- | --- |
| Image | `dist/Dockerfile.saas` |
| User | UID/GID `2001:2001` after startup |
| Cache | `GITACL_CACHE_DIR=/cache` |
| State | `GITACL_STATE_DIR=/tmp/git-acl` |
| Upstream | `GITACL_UPSTREAM_URL=https://github.com` |
| Health | `/healthz` |

The entrypoint starts as root to prepare a mounted volume, sets both directories to mode `0700`,
then replaces itself with `su-exec 2001:2001 /sbin/tini -g -- gitfacet-saas`.
