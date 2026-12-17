#!/usr/bin/env python3
"""Render Homebrew Formula/gfct.rb from a release version and SHA256SUMS."""

from __future__ import annotations

import argparse
import pathlib
import re
import sys

SEMVER_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+$")
REPO_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
SHA256_LINE_RE = re.compile(r"^([0-9a-f]{64})  ([^\s/]+)$")

TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-musl",
)


def parse_checksums(text: str, version: str) -> dict[str, str]:
    """Parse SHA256SUMS lines and require every expected release archive exactly once."""
    expected_files = {
        f"gfct-v{version}-{target}.tar.gz": target for target in TARGETS
    }
    by_target: dict[str, str] = {}
    for lineno, raw_line in enumerate(text.splitlines(), start=1):
        line = raw_line.strip()
        if not line:
            continue
        match = SHA256_LINE_RE.match(line)
        if not match:
            raise ValueError(
                f"invalid SHA256SUMS line {lineno}: {raw_line!r} "
                "(expected '<64-lowercase-hex>  <filename>')"
            )
        digest, filename = match.groups()
        target = expected_files.get(filename)
        if target is None:
            raise ValueError(
                f"unexpected archive in SHA256SUMS line {lineno}: {filename!r}"
            )
        if target in by_target:
            raise ValueError(f"duplicate checksum entry for {filename!r}")
        by_target[target] = digest

    missing = [
        f"gfct-v{version}-{target}.tar.gz"
        for target in TARGETS
        if target not in by_target
    ]
    if missing:
        raise ValueError(f"missing checksums for: {', '.join(missing)}")
    return by_target


def render_formula(version: str, checksums: dict[str, str], repo: str) -> str:
    """Render deterministic Ruby Homebrew formula for gfct."""
    if not SEMVER_RE.fullmatch(version):
        raise ValueError(
            f"invalid version {version!r}: expected X.Y.Z without leading 'v'"
        )
    if not REPO_RE.fullmatch(repo):
        raise ValueError(f"invalid repository {repo!r}: expected owner/name")

    base = f"https://github.com/{repo}/releases/download/v{version}"
    mac_arm_sha = checksums["aarch64-apple-darwin"]
    mac_intel_sha = checksums["x86_64-apple-darwin"]
    linux_arm_sha = checksums["aarch64-unknown-linux-musl"]
    linux_intel_sha = checksums["x86_64-unknown-linux-musl"]

    return (
        "# typed: false\n"
        "# frozen_string_literal: true\n"
        "\n"
        "class Gfct < Formula\n"
        '  desc "GitFacet CLI — OIDC login to a gateway and git credential helper"\n'
        '  homepage "https://gitfacet.com"\n'
        f'  version "{version}"\n'
        '  license "MIT"\n'
        "\n"
        "  on_macos do\n"
        "    on_arm do\n"
        f'      url "{base}/gfct-v{version}-aarch64-apple-darwin.tar.gz"\n'
        f'      sha256 "{mac_arm_sha}"\n'
        "    end\n"
        "    on_intel do\n"
        f'      url "{base}/gfct-v{version}-x86_64-apple-darwin.tar.gz"\n'
        f'      sha256 "{mac_intel_sha}"\n'
        "    end\n"
        "  end\n"
        "\n"
        "  on_linux do\n"
        "    on_arm do\n"
        f'      url "{base}/gfct-v{version}-aarch64-unknown-linux-musl.tar.gz"\n'
        f'      sha256 "{linux_arm_sha}"\n'
        "    end\n"
        "    on_intel do\n"
        f'      url "{base}/gfct-v{version}-x86_64-unknown-linux-musl.tar.gz"\n'
        f'      sha256 "{linux_intel_sha}"\n'
        "    end\n"
        "  end\n"
        "\n"
        "  def install\n"
        '    bin.install "gfct"\n'
        "  end\n"
        "\n"
        "  test do\n"
        '    assert_match "gfct #{version}", shell_output("#{bin}/gfct --version")\n'
        "  end\n"
        "end\n"
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True, help="Release version (X.Y.Z)")
    parser.add_argument("--checksums", required=True, help="Path to SHA256SUMS file")
    parser.add_argument(
        "--repo",
        default="gitfacet/homebrew-tap",
        help="GitHub owner/repo hosting release archives and tap",
    )
    parser.add_argument(
        "--output",
        default="-",
        help="Output formula path, or '-' for stdout",
    )
    args = parser.parse_args(argv)

    if not SEMVER_RE.fullmatch(args.version):
        print(
            f"render-formula: invalid version {args.version!r} (expected X.Y.Z)",
            file=sys.stderr,
        )
        return 1

    try:
        checksum_text = pathlib.Path(args.checksums).read_text(encoding="utf-8")
        checksums = parse_checksums(checksum_text, args.version)
        rendered = render_formula(args.version, checksums, args.repo)
    except (OSError, ValueError) as exc:
        print(f"render-formula: {exc}", file=sys.stderr)
        return 1

    if args.output == "-":
        sys.stdout.write(rendered)
    else:
        out_path = pathlib.Path(args.output)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(rendered, encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
