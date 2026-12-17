// POSIX shell installer served at GET /install.sh for installing `gfct` on macOS and Linux
// without Homebrew (e.g. Linux workstations, containers, CI runners, and AI agent sandboxes).

export const CLI_TAP_REPO = "gitfacet/homebrew-tap";

export const INSTALL_SCRIPT = `#!/bin/sh
set -eu

CLI_NAME="gfct"
RELEASE_BASE="\${GFCT_RELEASE_BASE:-https://github.com/${CLI_TAP_REPO}/releases}"
INSTALL_DIR="\${GFCT_INSTALL_DIR:-\${HOME}/.local/bin}"

fail() {
  printf '%s: %s\\n' "\$CLI_NAME" "\$1" >&2
  exit 1
}

need_cmd() {
  command -v "\$1" >/dev/null 2>&1 || fail "missing required command: \$1"
}

need_cmd curl
need_cmd tar
need_cmd mktemp
need_cmd uname

os=\$(uname -s)
arch=\$(uname -m)

case "\${os}:\${arch}" in
  Darwin:arm64|Darwin:aarch64)
    target="aarch64-apple-darwin"
    ;;
  Darwin:x86_64)
    target="x86_64-apple-darwin"
    ;;
  Linux:x86_64|Linux:amd64)
    target="x86_64-unknown-linux-musl"
    ;;
  Linux:aarch64|Linux:arm64)
    target="aarch64-unknown-linux-musl"
    ;;
  *)
    fail "unsupported platform: \${os} \${arch} (supported: macOS arm64/x86_64, Linux x86_64/aarch64)"
    ;;
esac

if [ -n "\${GFCT_VERSION:-}" ]; then
  case "\$GFCT_VERSION" in
    v*) tag="\$GFCT_VERSION" ;;
    *) tag="v\${GFCT_VERSION}" ;;
  esac
else
  effective=\$(curl -fsSLI -o /dev/null -w '%{url_effective}' "\${RELEASE_BASE}/latest") || fail "could not resolve latest release from \${RELEASE_BASE}/latest"
  effective=\${effective%/}
  tag=\${effective##*/}
fi

printf '%s' "\$tag" | grep -Eq '^v[0-9]+\\.[0-9]+\\.[0-9]+$' || fail "invalid release tag: \$tag"

archive="\${CLI_NAME}-\${tag}-\${target}.tar.gz"
base_download="\${RELEASE_BASE}/download/\${tag}"

tmp_dir=\$(mktemp -d)
trap 'rm -rf "\$tmp_dir"' EXIT HUP INT TERM

printf 'Downloading %s (%s)...\\n' "\$archive" "\$tag"
curl -fsSL -o "\${tmp_dir}/\${archive}" "\${base_download}/\${archive}" || fail "failed to download \${base_download}/\${archive}"
curl -fsSL -o "\${tmp_dir}/SHA256SUMS" "\${base_download}/SHA256SUMS" || fail "failed to download \${base_download}/SHA256SUMS"

expected_sha=\$(awk -v f="\$archive" '\$2 == f { print \$1; exit }' "\${tmp_dir}/SHA256SUMS")
printf '%s' "\$expected_sha" | grep -Eq '^[0-9a-f]{64}$' || fail "missing or invalid checksum for \${archive} in SHA256SUMS"

if command -v sha256sum >/dev/null 2>&1; then
  actual_sha=\$(sha256sum "\${tmp_dir}/\${archive}" | awk '{print \$1}')
elif command -v shasum >/dev/null 2>&1; then
  actual_sha=\$(shasum -a 256 "\${tmp_dir}/\${archive}" | awk '{print \$1}')
else
  fail "missing sha256sum or shasum to verify archive integrity"
fi

[ "\$actual_sha" = "\$expected_sha" ] || fail "checksum mismatch for \${archive} (expected \${expected_sha}, got \${actual_sha})"

tar -xzf "\${tmp_dir}/\${archive}" -C "\${tmp_dir}" "\$CLI_NAME" || fail "failed to extract \${CLI_NAME} from \${archive}"
[ -f "\${tmp_dir}/\${CLI_NAME}" ] || fail "archive \${archive} did not contain \${CLI_NAME}"

mkdir -p "\$INSTALL_DIR"
tmp_bin="\${INSTALL_DIR}/.\${CLI_NAME}.tmp.\$\$"
cp "\${tmp_dir}/\${CLI_NAME}" "\$tmp_bin"
chmod 755 "\$tmp_bin"

if ! version_out=\$("\$tmp_bin" --version 2>&1); then
  rm -f "\$tmp_bin"
  fail "extracted \${CLI_NAME} binary could not run: \${version_out}"
fi
mv -f "\$tmp_bin" "\${INSTALL_DIR}/\${CLI_NAME}"

printf 'Installed %s to %s/%s\\n' "\$version_out" "\$INSTALL_DIR" "\$CLI_NAME"

case ":\${PATH:-}:" in
  *:"\$INSTALL_DIR":*) ;;
  *)
    printf 'Add %s to your PATH:\\n  export PATH="%s:\$PATH"\\n' "\$INSTALL_DIR" "\$INSTALL_DIR"
    ;;
esac

printf 'Next: %s auth login --url https://git.gitfacet.com\\n' "\$CLI_NAME"
`;
