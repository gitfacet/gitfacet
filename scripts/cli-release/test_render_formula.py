#!/usr/bin/env python3
"""Unit tests for scripts/cli-release/render-formula.py."""

from __future__ import annotations

import importlib.util
import pathlib
import shutil
import subprocess
import tempfile
import unittest

SCRIPT_PATH = pathlib.Path(__file__).with_name("render-formula.py")
SPEC = importlib.util.spec_from_file_location("render_formula", SCRIPT_PATH)
assert SPEC and SPEC.loader
render_formula_mod = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(render_formula_mod)


SAMPLE_DIGESTS = {
    "aarch64-apple-darwin": "a" * 64,
    "x86_64-apple-darwin": "b" * 64,
    "x86_64-unknown-linux-musl": "c" * 64,
    "aarch64-unknown-linux-musl": "d" * 64,
}


def make_checksums(version: str, digests: dict[str, str] | None = None) -> str:
    chosen = SAMPLE_DIGESTS if digests is None else digests
    return "\n".join(
        f"{digest}  gfct-v{version}-{target}.tar.gz"
        for target, digest in chosen.items()
    ) + "\n"


class RenderFormulaTest(unittest.TestCase):
    def test_renders_valid_formula_and_checks_ruby_syntax(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            sums_path = tmp_path / "SHA256SUMS"
            out_path = tmp_path / "Formula" / "gfct.rb"
            sums_path.write_text(make_checksums("0.1.0"), encoding="utf-8")

            rc = render_formula_mod.main(
                [
                    "--version",
                    "0.1.0",
                    "--checksums",
                    str(sums_path),
                    "--repo",
                    "gitfacet/homebrew-tap",
                    "--output",
                    str(out_path),
                ]
            )
            self.assertEqual(rc, 0)
            content = out_path.read_text(encoding="utf-8")

            self.assertIn("class Gfct < Formula", content)
            self.assertIn('version "0.1.0"', content)
            self.assertIn('license "MIT"', content)
            self.assertIn(
                'url "https://github.com/gitfacet/homebrew-tap/releases/download/v0.1.0/gfct-v0.1.0-aarch64-apple-darwin.tar.gz"',
                content,
            )
            self.assertIn(f'sha256 "{"a" * 64}"', content)
            self.assertIn(
                'url "https://github.com/gitfacet/homebrew-tap/releases/download/v0.1.0/gfct-v0.1.0-x86_64-apple-darwin.tar.gz"',
                content,
            )
            self.assertIn(f'sha256 "{"b" * 64}"', content)
            self.assertIn(
                'url "https://github.com/gitfacet/homebrew-tap/releases/download/v0.1.0/gfct-v0.1.0-x86_64-unknown-linux-musl.tar.gz"',
                content,
            )
            self.assertIn(f'sha256 "{"c" * 64}"', content)
            self.assertIn(
                'url "https://github.com/gitfacet/homebrew-tap/releases/download/v0.1.0/gfct-v0.1.0-aarch64-unknown-linux-musl.tar.gz"',
                content,
            )
            self.assertIn(f'sha256 "{"d" * 64}"', content)
            self.assertIn('bin.install "gfct"', content)
            self.assertIn(
                'assert_match "gfct #{version}", shell_output("#{bin}/gfct --version")',
                content,
            )

            ruby = shutil.which("ruby")
            if ruby:
                proc = subprocess.run(
                    [ruby, "-c", str(out_path)],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_rejects_invalid_version(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            sums_path = pathlib.Path(tmp) / "SHA256SUMS"
            sums_path.write_text(make_checksums("0.1.0"), encoding="utf-8")
            for bad in ("v0.1.0", "0.1.0; rm -rf", "0.1", "latest"):
                rc = render_formula_mod.main(
                    ["--version", bad, "--checksums", str(sums_path)]
                )
                self.assertNotEqual(rc, 0, f"expected rejection for {bad!r}")

    def test_rejects_missing_target(self) -> None:
        partial = dict(SAMPLE_DIGESTS)
        del partial["x86_64-unknown-linux-musl"]
        with tempfile.TemporaryDirectory() as tmp:
            sums_path = pathlib.Path(tmp) / "SHA256SUMS"
            sums_path.write_text(make_checksums("0.1.0", partial), encoding="utf-8")
            rc = render_formula_mod.main(
                ["--version", "0.1.0", "--checksums", str(sums_path)]
            )
            self.assertNotEqual(rc, 0)

    def test_rejects_malformed_sha256(self) -> None:
        bad = dict(SAMPLE_DIGESTS)
        bad["aarch64-apple-darwin"] = "ABCD" * 16  # uppercase not allowed
        with tempfile.TemporaryDirectory() as tmp:
            sums_path = pathlib.Path(tmp) / "SHA256SUMS"
            sums_path.write_text(make_checksums("0.1.0", bad), encoding="utf-8")
            rc = render_formula_mod.main(
                ["--version", "0.1.0", "--checksums", str(sums_path)]
            )
            self.assertNotEqual(rc, 0)

    def test_rejects_duplicate_entries(self) -> None:
        line = f"{'a' * 64}  gfct-v0.1.0-aarch64-apple-darwin.tar.gz\n"
        text = make_checksums("0.1.0") + line
        with tempfile.TemporaryDirectory() as tmp:
            sums_path = pathlib.Path(tmp) / "SHA256SUMS"
            sums_path.write_text(text, encoding="utf-8")
            rc = render_formula_mod.main(
                ["--version", "0.1.0", "--checksums", str(sums_path)]
            )
            self.assertNotEqual(rc, 0)


if __name__ == "__main__":
    unittest.main()
