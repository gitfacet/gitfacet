// Fournisseur « fait main » : une paire de cles generee par le test, un document de
// decouverte et un jeu de cles publiques servis en HTTPS, des jetons signes par le script.
// Sert aux cas que le conteneur ne sait pas produire : rotation de cles, cle usurpant un `kid`.

import https from 'node:https';
import { readFileSync } from 'node:fs';
import { generateKeyPair, exportJWK, SignJWT } from 'jose';

export async function newKey(kid) {
  const { publicKey, privateKey } = await generateKeyPair('RS256', { extractable: true });
  const jwk = { ...(await exportJWK(publicKey)), kid, alg: 'RS256', use: 'sig' };
  return { kid, privateKey, jwk };
}

export async function startHandmadeIdp({ certFile, keyFile }) {
  let published = [];
  const server = https.createServer(
    { cert: readFileSync(certFile), key: readFileSync(keyFile) },
    (req, res) => {
      const base = `https://localhost:${server.address().port}`;
      const send = (body) => {
        res.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'public, max-age=600' });
        res.end(JSON.stringify(body));
      };
      if (req.url === '/.well-known/openid-configuration') {
        return send({ issuer: base, jwks_uri: `${base}/jwks`, id_token_signing_alg_values_supported: ['RS256'] });
      }
      // Decouverte volontairement incoherente : annonce un autre emetteur que son adresse.
      if (req.url === '/menteur/.well-known/openid-configuration') {
        return send({ issuer: 'https://accounts.google.com', jwks_uri: `${base}/jwks` });
      }
      if (req.url === '/jwks') return send({ keys: published.map((k) => k.jwk) });
      res.writeHead(404).end();
    },
  );
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const issuer = `https://localhost:${server.address().port}`;

  return {
    issuer,
    publish(keys) {
      published = keys;
    },
    async sign(key, claims, header = {}) {
      const now = Math.floor(Date.now() / 1000);
      return new SignJWT({ iss: issuer, iat: now, exp: now + 3600, ...claims })
        .setProtectedHeader({ alg: 'RS256', kid: key.kid, typ: 'JWT', ...header })
        .sign(key.privateKey);
    },
    close: () => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }),
  };
}
