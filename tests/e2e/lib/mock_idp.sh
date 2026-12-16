# shellcheck shell=bash
# Wait for a mock OIDC provider (tests/e2e/oidc/mock-idp.py, tests/e2e/security/idp.py) to
# publish its ready file.
#
# Before it serves anything the provider creates a test CA, a TLS certificate and a signing key:
# three 2048-bit RSA key generations with openssl. That takes well under a second on a laptop but
# several seconds, and sometimes tens of seconds, on a loaded CI runner, so the bound is generous.
# The wait still ends as soon as the file appears, fails at once if the provider exits, and shows
# the end of the provider's log when it fails.

# wait_mock_idp <ready-file> <pid> <log-file> [timeout-seconds]
wait_mock_idp() {
  local ready="$1" pid="$2" log="$3" timeout="${4:-${GITACL_MOCK_IDP_TIMEOUT_SECS:-120}}"
  local deadline=$((SECONDS + timeout)) reason
  while :; do
    [ -s "$ready" ] && return 0
    if ! kill -0 "$pid" 2>/dev/null; then
      # The provider may have written the file just before exiting.
      [ -s "$ready" ] && return 0
      reason="mock-idp exited before becoming ready"
      break
    fi
    if [ "$SECONDS" -ge "$deadline" ]; then
      reason="mock-idp not ready after ${timeout}s"
      break
    fi
    sleep 0.2
  done
  echo "$reason" >&2
  echo "--- last lines of $log ---" >&2
  tail -n 40 "$log" >&2 2>/dev/null || echo "(no log)" >&2
  return 1
}
