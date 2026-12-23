#!/usr/bin/env bash
# require-free-disk.sh <GiB> [dir]: stop before a load job fills the disk shared with every CI job.
# Checks the volume of dir (default: the working directory) and the one that holds Docker's images,
# volumes and build cache, when this machine can see it (not on macOS, where Docker runs in a VM).
set -euo pipefail
need=${1:?minimum free GiB}
paths=("${2:-.}")
docker_root=$(docker info --format '{{.DockerRootDir}}' 2>/dev/null || true)
if [ -n "$docker_root" ] && [ -d "$docker_root" ]; then paths+=("$docker_root"); fi
for path in "${paths[@]}"; do
  free_gib=$(($(df -Pk "$path" | awk 'NR==2 {print $4}') / 1048576))
  echo "free disk on the volume of $path: $free_gib GiB, required: $need GiB"
  if [ "$free_gib" -lt "$need" ]; then
    echo "not enough free disk: free space on this volume, then start again" >&2
    exit 1
  fi
done
