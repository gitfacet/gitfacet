#!/usr/bin/env python3
"""Synthetic repository generator for the load and robustness suite (no real data).

Builds, with `git fast-import`, a repository shaped like a company "brain":

  .org/users.yaml           identities `admin` and u01..uNN
  .permissions              root granting only `admin: admin` (the repository admin, ADR-019): a
                            folder is visible to u01..uNN only through its own grants
  f-NNN/                    one folder per index: written by owner(N), read by reader(N);
                            MARK.txt holds a marker unique to the folder, doc-*.txt filler files
  bulk-NN/                  heavy folders (incompressible binary files) visible to the repository
                            admin and to `wide` only: they make the repository big without being in
                            the view of u01..uNN
  `wide`                    also reads the first `wide_folders` folders: a large view (~22
                            folders and the bulk data, like the biggest stress-tested view)

owner(N) = u[(N % ids) + 1], reader(N) = u[((N + 1) % ids) + 1]: every identity owns
folders/ids folders and reads the folders of the previous identity, so a commit by uK in its
folder must propagate to u(K+1) and stay invisible to everyone else.

After the import, `history` small commits (one file each, rotating over folders) extend `main`.
Dates are fixed and content comes from a seeded generator: the same parameters always give the
same commit IDs.

Outputs in --out: repo.git (bare), seed.bundle (main), manifest.tsv (one line per folder:
folder, owner, reader, marker, extra readers), bulk.tsv (bulk folders) and profile.env
(parameters, sizes).

Usage: gen-repo.py --out DIR [--profile small|large] [--folders N] [--ids N]
                   [--files-per-folder N] [--file-bytes N] [--bulk-folders N]
                   [--bulk-files N] [--bulk-file-bytes N] [--history N] [--wide-folders N]
                   [--seed N]
"""
import argparse
import os
import random
import shutil
import subprocess
import sys

# Dataset format: 2 = repository admin granted in the root .permissions (ADR-019).
GEN_FORMAT = 2

PROFILES = {
    # Every pull request: seconds to build, ~70 MiB, a few hundred files.
    "small": dict(folders=40, ids=20, files_per_folder=20, file_bytes=1024, bulk_folders=2,
                  bulk_files=16, bulk_file_bytes=2 << 20, history=20, wide_folders=22),
    # Nightly or manual: order of magnitude of the stress-tested instance (Dec 11, 2026):
    # 150 folders, >= 100,000 files, >= 1 GiB.
    "large": dict(folders=150, ids=24, files_per_folder=700, file_bytes=2048, bulk_folders=8,
                  bulk_files=64, bulk_file_bytes=2 << 20, history=200, wide_folders=22),
}
EPOCH = 1767258000  # 2026-01-01T09:00:00Z


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--profile", default="small", choices=sorted(PROFILES))
    for k in PROFILES["small"]:
        ap.add_argument("--" + k.replace("_", "-"), type=int)
    ap.add_argument("--seed", type=int, default=20261211)
    a = ap.parse_args()
    p = dict(PROFILES[a.profile])
    for k in p:
        v = getattr(a, k)
        if v is not None:
            p[k] = v
    rnd = random.Random(a.seed)
    ids = [f"u{i:02d}" for i in range(1, p["ids"] + 1)]
    out = os.path.abspath(a.out)
    repo = os.path.join(out, "repo.git")
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    subprocess.run(["git", "init", "-q", "--bare", "-b", "main", repo], check=True)
    fi = subprocess.Popen(["git", "-C", repo, "fast-import", "--quiet", "--done"],
                          stdin=subprocess.PIPE)
    w = fi.stdin
    mark = [0]
    total = {"files": 0, "bytes": 0}

    def blob(data):
        mark[0] += 1
        w.write(b"blob\nmark :%d\ndata %d\n" % (mark[0], len(data)))
        w.write(data)
        w.write(b"\n")
        total["files"] += 1
        total["bytes"] += len(data)
        return mark[0]

    def text(n):
        # Printable, mildly compressible filler.
        return rnd.randbytes(n // 2).hex().encode()[:n]

    files = []  # (path, mark)
    users = ["version: 2", "users:", "  admin:", "    sub: user_admin"]
    for u in ids + ["wide"]:
        users += [f"  {u}:", f"    sub: user_{u}"]
    files.append((".org/users.yaml", blob(("\n".join(users) + "\n").encode())))
    # Folders all inherit, so the repository admin sees the whole tree (full-clone cases).
    files.append((".permissions", blob(b"version: 2\ngrants:\n  admin: admin\n")))
    files.append(("README.md", blob(b"Synthetic repository for the GitFacet load suite.\n")))
    manifest = []
    width = max(3, len(str(p["folders"])))
    for n in range(p["folders"]):
        folder = f"f-{n:0{width}d}"
        owner, reader = ids[n % len(ids)], ids[(n + 1) % len(ids)]
        if owner == reader:
            reader = ids[0]
        marker = f"MARK-{folder}-{rnd.randbytes(6).hex()}"
        extra = ["wide"] if n < p["wide_folders"] else []
        perms = f"version: 2\ninherit: true\ngrants:\n  {owner}: write\n  {reader}: read\n"
        perms += "".join(f"  {e}: read\n" for e in extra)
        files.append((f"{folder}/.permissions", blob(perms.encode())))
        files.append((f"{folder}/MARK.txt", blob(f"{marker}\n".encode())))
        for i in range(p["files_per_folder"]):
            files.append((f"{folder}/doc-{i:05d}.txt", blob(text(p["file_bytes"]))))
        manifest.append((folder, owner, reader, marker, ",".join(extra)))
    bulk = []
    for b in range(p["bulk_folders"]):
        folder = f"bulk-{b:02d}"
        bulk.append(folder)
        files.append((f"{folder}/.permissions", blob(b"version: 2\ninherit: true\ngrants:\n  wide: read\n")))
        for i in range(p["bulk_files"]):
            files.append((f"{folder}/blob-{i:04d}.bin", blob(rnd.randbytes(p["bulk_file_bytes"]))))

    def commit(msg, changes, t):
        stamp = f"{EPOCH + t} +0000"
        msg = msg.encode()
        w.write(b"commit refs/heads/main\n")
        w.write(f"author Generator <generator@example.test> {stamp}\n".encode())
        w.write(f"committer Generator <generator@example.test> {stamp}\n".encode())
        w.write(b"data %d\n%s\n" % (len(msg), msg))
        for path, m in changes:
            w.write(f"M 100644 :{m} {path}\n".encode())
        w.write(b"\n")

    commit("init: synthetic dataset", files, 0)
    for h in range(p["history"]):
        folder = manifest[h % len(manifest)][0]
        m = blob(text(256))
        commit(f"history: update {folder} ({h + 1})", [(f"{folder}/history.txt", m)], 60 * (h + 1))
    w.write(b"done\n")
    w.close()
    if fi.wait() != 0:
        sys.exit("git fast-import failed")
    subprocess.run(["git", "-C", repo, "bundle", "create", os.path.join(out, "seed.bundle"), "main"],
                   check=True, stderr=subprocess.DEVNULL)
    with open(os.path.join(out, "manifest.tsv"), "w") as f:
        for row in manifest:
            f.write("\t".join(row) + "\n")
    with open(os.path.join(out, "bulk.tsv"), "w") as f:
        f.write("".join(b + "\n" for b in bulk))
    size = os.path.getsize(os.path.join(out, "seed.bundle"))
    with open(os.path.join(out, "profile.env"), "w") as f:
        f.write(f"GEN_PROFILE={a.profile}\n")
        # Bumped whenever the dataset's rules change, so load/lib.sh rebuilds a stale cache.
        f.write(f"GEN_FORMAT={GEN_FORMAT}\n")
        for k, v in p.items():
            f.write(f"GEN_{k.upper()}={v}\n")
        f.write(f"GEN_IDENTITIES='{' '.join(ids)}'\n")
        f.write(f"GEN_TOTAL_FILES={total['files']}\nGEN_TOTAL_BYTES={total['bytes']}\n")
        f.write(f"GEN_BUNDLE_BYTES={size}\n")
    print(f"generated {a.profile}: {p['folders']} folders + {p['bulk_folders']} bulk, "
          f"{total['files']} blobs, {total['bytes'] >> 20} MiB raw, bundle {size >> 20} MiB, "
          f"{p['history'] + 1} commits")


if __name__ == "__main__":
    main()
