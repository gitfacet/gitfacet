# GitFacet managed runner: the root filesystem of one ephemeral Fly Machine per job.
# Both base images are multi-arch indexes pinned by digest. Fly runs linux/amd64.
ARG NODE_TAG=24.24.0-bookworm-slim
ARG NODE_DIGEST=sha256:57701ab7c5e907b8a28c043c4ae5dad66156fc2016bc05602f07d688cf2c0202
ARG UBUNTU_TAG=24.04
ARG UBUNTU_DIGEST=sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09

FROM node:${NODE_TAG}@${NODE_DIGEST} AS node

FROM ubuntu:${UBUNTU_TAG}@${UBUNTU_DIGEST}
# Ubuntu removes superseded package versions from its archive, so exact pins would break the build.
# The published image digest is what fixes the versions a job gets.
RUN export DEBIAN_FRONTEND=noninteractive \
 && apt-get update \
 && apt-get upgrade -y \
 && apt-get install -y --no-install-recommends \
    bash ca-certificates coreutils curl g++ gcc git gzip jq libc6-dev make openssh-client \
    pkg-config python3 python3-pip python3-venv sudo tar unzip xz-utils zip \
 && rm -rf /var/lib/apt/lists/*
# As on GitHub's ubuntu-latest, `pip install` and `npm install -g` also work without sudo. Both install
# into ~/.local, which is on the PATH of the job only: every directory on the entrypoint's PATH stays
# owned by root.
RUN groupadd --gid 10001 runner \
 && useradd --uid 10001 --gid 10001 --create-home --shell /bin/bash runner \
 && echo 'runner ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/runner \
 && chmod 0440 /etc/sudoers.d/runner \
 && visudo -cf /etc/sudoers.d/runner \
 && printf '[global]\nbreak-system-packages = true\n' >/etc/pip.conf \
 && echo 'prefix=/home/runner/.local' >/usr/local/etc/npmrc \
 && ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
 && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx \
 && ln -s ../lib/node_modules/corepack/dist/corepack.js /usr/local/bin/corepack
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
COPY --chmod=0555 entrypoint.sh /usr/local/bin/gitfacet-run
ENV HOME=/home/runner PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
USER 10001:10001
WORKDIR /home/runner
# npm and corepack are also global packages of the job, so that it can upgrade them and run
# `corepack enable` without sudo. The copies in /usr/local stay as they are.
RUN mkdir -p .local/bin .local/lib/node_modules \
 && ln -s /usr/local/lib/node_modules/npm /usr/local/lib/node_modules/corepack .local/lib/node_modules/ \
 && ln -s ../lib/node_modules/npm/bin/npm-cli.js .local/bin/npm \
 && ln -s ../lib/node_modules/npm/bin/npx-cli.js .local/bin/npx \
 && ln -s ../lib/node_modules/corepack/dist/corepack.js .local/bin/corepack
ENTRYPOINT ["/bin/bash", "-p", "/usr/local/bin/gitfacet-run"]
