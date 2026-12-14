#!/usr/bin/env bash
# Generate the ephemeral HTTPS issuer, CA, and RS256 key used by --oidc.
set -euo pipefail
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
D="$SCRIPT_DIR/.work/oidc"
rm -rf "$D"; mkdir -p "$D/tls" "$D/keys" "$D/www/.well-known"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=GitFacet local CA" -keyout "$D/keys/ca.key" -out "$D/tls/ca.pem" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=idp" -keyout "$D/tls/idp.key" -out "$D/tls/idp.csr" 2>/dev/null
printf 'subjectAltName=DNS:idp\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n' >"$D/tls/ext"
openssl x509 -req -in "$D/tls/idp.csr" -CA "$D/tls/ca.pem" -CAkey "$D/keys/ca.key" -CAserial "$D/keys/ca.srl" -CAcreateserial -days 2 -extfile "$D/tls/ext" -out "$D/tls/idp.pem" 2>/dev/null
rm -f "$D/tls/idp.csr" "$D/tls/ext"
openssl genrsa -out "$D/keys/A.pem" 2048 2>/dev/null
python3 - "$D/keys/A.pem" "$D/www/jwks" <<'PY'
import base64, json, subprocess, sys
pem, out = sys.argv[1:]
text = subprocess.check_output(["openssl", "rsa", "-in", pem, "-noout", "-modulus"], stderr=subprocess.DEVNULL).decode()
n = base64.urlsafe_b64encode(bytes.fromhex(text.split("=",1)[1].strip())).rstrip(b"=").decode()
json.dump({"keys":[{"kty":"RSA","use":"sig","alg":"RS256","kid":"A","n":n,"e":"AQAB"}]}, open(out,"w"))
PY
printf '{"issuer":"https://idp:8443","jwks_uri":"https://idp:8443/jwks","id_token_signing_alg_values_supported":["RS256"]}' >"$D/www/.well-known/openid-configuration"
cat >"$D/lighttpd.conf" <<'CONF'
server.document-root = "/idp/www"
server.port = 8443
server.username = "lighttpd"
server.groupname = "lighttpd"
server.modules = ( "mod_openssl", "mod_staticfile" )
ssl.engine = "enable"
ssl.pemfile = "/idp/tls/idp.pem"
ssl.privkey = "/idp/tls/idp.key"
mimetype.assign = ( ".json" => "application/json" )
CONF
chmod 700 "$D/keys"
chmod 600 "$D/keys/A.pem" "$D/keys/ca.key" "$D/keys/ca.srl"
chmod -R a+rX "$D/www" "$D/tls"
chmod a+r "$D/lighttpd.conf"
printf 'IDENTITY_PROVIDER=oidc\nPUBLIC_URL=http://127.0.0.1:18080\n' >"$SCRIPT_DIR/.work/compose.env"
