#!/usr/bin/env bash
# josh-proxy hardened everywhere its launch is documented in server/; the gateway refuses to
# start in front of a stock josh-proxy (without the settings disallowing arbitrary SHA requests),
# so no hidden object is ever served through it.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 09 "MUST HOLD + OBS" "server/ docs: hardened josh everywhere; gateway in front of unhardened josh refuses to start, serves nothing"
env_ensure
reset_depot
SERVER_DIR="$E2E_DIR/../../server"
SETTINGS="uploadpack.allowAnySHA1InWant uploadpack.allowReachableSHA1InWant uploadpack.allowTipSHA1InWant"

# --- (a) Every documented way to launch josh in server/ sets all three settings to false.
# Launch files: README, e2e script, and any file in server/ invoking josh-proxy (scripts,
# compose, Dockerfile) outside Rust code and target/.
launchers="$(cd "$SERVER_DIR" && grep -rlE 'josh-proxy( |:)|joshproject/josh-proxy' --exclude-dir=target --exclude-dir=crates . | sort | tr '\n' ' ' | sed 's/ $//')"
say "files in server/ launching josh-proxy: $launchers"
inclut() {
  case " $launchers " in *" ./README.md "*) ;; *) echo "no ($launchers)"; return ;; esac
  case " $launchers " in *" ./tests/e2e.sh "*) echo yes ;; *) echo "no ($launchers)" ;; esac
}
must "README and e2e test are included" "yes" "$(inclut)"
manque=""
for f in $launchers; do
  for k in $SETTINGS; do
    # Setting and false value, written as GIT_CONFIG_KEY_n=<setting> … GIT_CONFIG_VALUE_n=false.
    n="$(grep -oE "GIT_CONFIG_KEY_[0-9]+=$k" "$SERVER_DIR/$f" | head -1 | sed -E 's/GIT_CONFIG_KEY_([0-9]+)=.*/\1/')"
    if [ -z "$n" ] || ! grep -qE "GIT_CONFIG_VALUE_$n=false" "$SERVER_DIR/$f"; then manque="$manque $f:$k"; fi
  done
  grep -qE 'GIT_CONFIG_COUNT=3' "$SERVER_DIR/$f" || manque="$manque $f:GIT_CONFIG_COUNT"
done
must "every documented launch sets all three uploadpack.* settings to false" "" "${manque# }"

# --- (b) Same gateway in front of stock josh (josh-vanilla, without those settings).
"${COMPOSE[@]}" up -d passerelle-vanilla >/dev/null 2>&1
etat=""
for _ in $(seq 1 240); do  # up to 2 min: under load, josh-vanilla can be slow to answer the probe
  etat="$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$("${COMPOSE[@]}" ps -aq passerelle-vanilla)" 2>/dev/null)"
  [ "${etat%% *}" = exited ] && break; sleep 0.5
done
must "gateway in front of unhardened josh: exits on its own (code 2)" "exited 2" "$etat"
must "its log explains the reason" "yes" \
  "$("${COMPOSE[@]}" logs --no-color passerelle-vanilla 2>/dev/null | grep 'unhardened josh-proxy' >/dev/null && echo yes || echo no)"
say "log: $("${COMPOSE[@]}" logs --no-color --no-log-prefix passerelle-vanilla 2>/dev/null | grep -m1 'unhardened' | sed 's/.*ERROR//' | cut -c1-220)"
resolve_ports
run git clone -q "$(gwv_url alice)" "$WORK/v"
must "alice: clone via comparison gateway impossible" "refused" "$([ "$RC" != 0 ] && echo refused || echo succeeded)"
SECRET="$(up_git rev-parse main:rh/direction/grille.md)"
must "hidden blob was not received anywhere" "" "$(list_markers "$WORK/v" 'MARQUEUR-SECRET-GRILLE' 2>/dev/null)"

# --- (c) Main gateway (hardened josh) refuses the same blob requested by SHA.
run git clone -q "$(gw_url alice)" "$WORK/a"
run git -C "$WORK/a" fetch -q origin "$SECRET"
must "main gateway: hidden blob requested by SHA -> refused" "refused absent" \
  "$([ "$RC" != 0 ] && echo refused || echo obtained) $(git -C "$WORK/a" cat-file -e "$SECRET" 2>/dev/null && echo present || echo absent)"
run git -C "$WORK/a" fetch -q origin "$C4"
must "main gateway: upstream commit C4 requested by SHA -> refused" "absent" \
  "$(git -C "$WORK/a" cat-file -e "$C4" 2>/dev/null && echo present || echo absent)"
obs "stock josh advertises capabilities betraying missing hardening" "allow-tip-sha1-in-want" \
  "$("${COMPOSE[@]}" logs --no-color passerelle-vanilla 2>/dev/null | grep -o 'advertises "[a-z0-9-]*"' | head -1 | sed 's/advertises "//; s/"//')"
finish
