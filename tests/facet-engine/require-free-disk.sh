#!/usr/bin/env bash
# require-free-disk.sh <GiB> [path]: stop before a load job fills the disk shared with every CI job.
set -euo pipefail
need=${1:?minimum free GiB}
path=${2:-/}
free_kib=$(df -Pk "$path" | awk 'NR==2 {print $4}')
free_gib=$((free_kib / 1048576))
echo "free disk on $path: $free_gib GiB, required: $need GiB"
if [ "$free_gib" -lt "$need" ]; then
  echo "not enough free disk: free space on the runner, then start the campaign again" >&2
  exit 1
fi
