// Cas de test du verificateur de reference. Lance par run.sh (ne pas executer seul).
// Entrees : MOCK_BASE (faux fournisseur en conteneur), WORK (dossier temporaire),
// NODE_EXTRA_CA_CERTS (certificat de test, fixe par run.sh avant le demarrage de Node).

import { createHash, randomBytes } from 'node:crypto';
import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { SignJWT } from 'jose';
import { createVerifier } from './verifier.mjs';
import { startHandmadeIdp, newKey } from './handmade-idp.mjs';
import { startGatewayStub } from './gateway-stub.mjs';

const MOCK_BASE = process.env.MOCK_BASE;
const WORK = process.env.WORK;
if (!MOCK_BASE || !WORK) throw new Error('MOCK_BASE et WORK sont requis (lancer run.sh)');

// Configuration de la passerelle simulee : la meme forme qu'en production, autres valeurs.
const ORG_DOMAIN = 'acme.test';
const WEB_CLIENT = 'gitacl-web'; // client OAuth « application web » (connexion navigateur)
const CLI_CLIENT = 'gitacl-cli'; // client OAuth « application de bureau » (git en ligne de commande)
const GATEWAY_AUD = 'https://git.acme.test'; // destinataire choisi par les comptes de service
const SA_EMAIL = 'ci-bot@acme-ci.iam.gserviceaccount.com';
const GOOGLE_ISSUER_ID = 'google'; // emetteur simule dans le conteneur
const env = (issuer, extra = {}) => ({
  OIDC_ISSUER: issuer,
  OIDC_AUDIENCES: `${WEB_CLIENT},${CLI_CLIENT},${GATEWAY_AUD}`,
  ORG_DOMAIN,
  OIDC_SERVICE_ACCOUNTS: `${SA_EMAIL}=agent-ci`,
  OIDC_JWKS_COOLDOWN_SECONDS: '0',
  ...extra,
});

const now = () => Math.floor(Date.now() / 1000);
const b64u = (buf) => Buffer.from(buf).toString('base64url');
const human = (login, sub, extra = {}) => ({
  sub,
  email: `${login}@${ORG_DOMAIN}`,
  email_verified: true,
  hd: ORG_DOMAIN,
  name: login,
  ...extra,
});

// Parcours navigateur complet, sans clic : page de connexion, formulaire, redirection
// avec code, echange du code contre les jetons (code d'autorisation + PKCE, nonce, state).
async function browserLogin({ issuerId = GOOGLE_ISSUER_ID, clientId = WEB_CLIENT, username, claims, nonce }) {
  const verifier = b64u(randomBytes(32));
  const challenge = b64u(createHash('sha256').update(verifier).digest());
  const state = b64u(randomBytes(12));
  nonce ??= b64u(randomBytes(12));
  const redirectUri = 'http://127.0.0.1:9/callback';
  const q = new URLSearchParams({
    client_id: clientId,
    response_type: 'code',
    scope: 'openid email profile',
    redirect_uri: redirectUri,
    state,
    nonce,
    code_challenge: challenge,
    code_challenge_method: 'S256',
  });
  const authorize = `${MOCK_BASE}/${issuerId}/authorize?${q}`;
  const page = await fetch(authorize);
  if (page.status !== 200 || !(await page.text()).includes('name="username"')) {
    throw new Error(`page de connexion inattendue (${page.status})`);
  }
  const form = new URLSearchParams({ username, claims: JSON.stringify(claims) });
  const login = await fetch(authorize, { method: 'POST', body: form, redirect: 'manual' });
  const location = new URL(login.headers.get('location'));
  if (location.searchParams.get('state') !== state) throw new Error('state different au retour');
  const tokenRes = await fetch(`${MOCK_BASE}/${issuerId}/token`, {
    method: 'POST',
    body: new URLSearchParams({
      grant_type: 'authorization_code',
      code: location.searchParams.get('code'),
      redirect_uri: redirectUri,
      client_id: clientId,
      code_verifier: verifier,
    }),
  });
  const body = await tokenRes.json();
  if (!body.id_token) throw new Error(`pas de id_token: ${JSON.stringify(body)}`);
  return { idToken: body.id_token, nonce };
}

const results = [];
async function check(name, expected, fn) {
  let got;
  let detail;
  try {
    const who = await fn();
    got = 'acceptee';
    detail = who ? `${who.kind}:${who.login}` : '';
  } catch (e) {
    got = 'refusee';
    detail = e.code ?? `erreur: ${e.message}`;
  }
  results.push({ name, expected, got, detail, ok: `${got} ${detail}`.trim() === expected });
}

// ---------------------------------------------------------------------------
// A. Faux fournisseur en conteneur (navikt/mock-oauth2-server), parcours navigateur
// ---------------------------------------------------------------------------
const issuer = `${MOCK_BASE}/${GOOGLE_ISSUER_ID}`;
const v = await createVerifier(env(issuer));
const t = now();

const alice = await browserLogin({ username: 'alice', claims: human('alice', '100000000000000000001') });
await check('identite valide (alice, client web, parcours navigateur)', 'acceptee human:alice', () =>
  v.verify(alice.idToken, { nonce: alice.nonce }));

const bob = await browserLogin({ clientId: CLI_CLIENT, username: 'bob', claims: human('bob', '100000000000000000002') });
await check('deuxieme identite (bob, client CLI)', 'acceptee human:bob', () => v.verify(bob.idToken));

const neg = async (name, code, claims, opts = {}) => {
  const { idToken, nonce } = await browserLogin({ username: 'mallory', claims, ...opts });
  await check(name, `refusee ${code}`, () => v.verify(idToken, { nonce: opts.verifyNonce ?? nonce }));
};
await neg('domaine hd etranger', 'hd', human('mallory', '200', { email: 'mallory@evil.test', hd: 'evil.test' }));
await neg('hd absent (compte Gmail personnel)', 'hd', { sub: '201', email: 'mallory@gmail.com', email_verified: true });
await neg('email non verifie', 'email_verified', human('alice', '202', { email_verified: false }));
await neg('email absent (scope email non demande)', 'email', { sub: '203', hd: ORG_DOMAIN });
await neg('email d\'un domaine secondaire malgre hd correct', 'email_domaine', human('alice', '204', { email: 'alice@acme-labs.test' }));
await neg('jeton expire', 'exp', human('alice', '205', { iat: t - 7200, exp: t - 3600 }));
await neg('duree de vie excessive (30 jours)', 'duree', human('alice', '206', { exp: t + 30 * 86400 }));
await neg('emis dans le futur (iat)', 'iat', human('alice', '207', { iat: t + 3600, exp: t + 7200 }));
await neg('destinataire aud etranger', 'aud', human('alice', '208', { aud: 'autre-appli' }));
await neg('aud multiple (bon client + un autre)', 'aud', human('alice', '209', { aud: [WEB_CLIENT, 'autre-appli'] }));
await neg('emetteur iss etranger', 'iss', human('alice', '210', { iss: 'https://evil.example' }));
await neg('nonce rejoue (autre session navigateur)', 'nonce', human('alice', '211'), { verifyNonce: 'nonce-d-une-autre-session' });
await neg('compte de service non liste', 'hd', { sub: '212', email: 'intrus@autre.iam.gserviceaccount.com', email_verified: true, aud: GATEWAY_AUD });

// Signe par une cle inconnue : un autre emetteur du conteneur, qui se fait passer pour le bon.
const rogue = await browserLogin({ issuerId: 'rogue', username: 'mallory', claims: { ...human('alice', '213'), iss: issuer, aud: WEB_CLIENT } });
await check('signe par une cle inconnue (kid absent du jeu de cles)', 'refusee cle_inconnue', () => v.verify(rogue.idToken));

const [h, p] = alice.idToken.split('.');
const header = JSON.parse(Buffer.from(h, 'base64url'));
await check('sans signature (alg none)', 'refusee alg', () =>
  v.verify(`${b64u(JSON.stringify({ alg: 'none', typ: 'JWT' }))}.${p}.`));

// Confusion d'algorithme : HMAC avec la cle publique du fournisseur comme secret.
const pubJwk = (await (await fetch(v.discovery.jwks_uri)).json()).keys.find((k) => k.kid === header.kid);
const hs = await new SignJWT(JSON.parse(Buffer.from(p, 'base64url')))
  .setProtectedHeader({ alg: 'HS256', kid: header.kid })
  .sign(new TextEncoder().encode(JSON.stringify(pubJwk)));
await check('confusion d\'algorithme (HS256 avec la cle publique)', 'refusee alg', () => v.verify(hs));

const forged = JSON.parse(Buffer.from(p, 'base64url'));
forged.email = `carole@${ORG_DOMAIN}`;
await check('contenu modifie apres signature', 'refusee signature', () =>
  v.verify(`${h}.${b64u(JSON.stringify(forged))}.${alice.idToken.split('.')[2]}`));

const sa = await browserLogin({ username: 'ci-bot', claims: { sub: '300000000000000000001', azp: '300000000000000000001', email: SA_EMAIL, email_verified: true, aud: GATEWAY_AUD } });
await check('compte de service liste (agent sans navigateur)', 'acceptee agent:agent-ci', () => v.verify(sa.idToken));

// ---------------------------------------------------------------------------
// B. Fournisseur fait main : rotation de cles et decouverte incoherente
// ---------------------------------------------------------------------------
const tls = join(WORK, 'tls');
const hm = await startHandmadeIdp({ certFile: join(tls, 'cert.pem'), keyFile: join(tls, 'key.pem') });
try {
  const keyA = await newKey('cle-2026-a');
  const keyB = await newKey('cle-2026-b');
  hm.publish([keyA]);
  const vh = await createVerifier(env(hm.issuer));
  const claims = { ...human('alice', '100000000000000000001'), aud: WEB_CLIENT };
  await check('fait main : cle A, avant rotation', 'acceptee human:alice', async () => vh.verify(await hm.sign(keyA, claims)));
  hm.publish([keyA, keyB]); // le fournisseur publie la nouvelle cle et signe avec elle
  await check('fait main : cle B, apres rotation (cle publique rechargee)', 'acceptee human:alice', async () =>
    vh.verify(await hm.sign(keyB, claims)));
  const usurper = await newKey('cle-2026-b'); // meme kid, autre cle privee
  await check('fait main : kid connu mais cle differente', 'refusee signature', async () => vh.verify(await hm.sign(usurper, claims)));
  await check('config : decouverte annoncant un autre emetteur', 'refusee config', () => createVerifier(env(`${hm.issuer}/menteur`)));
  await check('config : emetteur en http', 'refusee config', () => createVerifier(env(issuer.replace('https:', 'http:'))));
} finally {
  await hm.close();
}

// ---------------------------------------------------------------------------
// C. git en ligne de commande : jeton d'identite presente comme mot de passe HTTP
// ---------------------------------------------------------------------------
const gitEnv = {
  ...process.env,
  GIT_CONFIG_GLOBAL: '/dev/null',
  GIT_CONFIG_NOSYSTEM: '1',
  GIT_TERMINAL_PROMPT: '0',
  GIT_AUTHOR_NAME: 'test', GIT_AUTHOR_EMAIL: 'test@acme.test',
  GIT_COMMITTER_NAME: 'test', GIT_COMMITTER_EMAIL: 'test@acme.test',
  GIT_AUTHOR_DATE: '2026-01-01T00:00:00Z', GIT_COMMITTER_DATE: '2026-01-01T00:00:00Z',
};
const repos = join(WORK, 'repos');
mkdirSync(repos, { recursive: true });
const seed = join(WORK, 'seed');
execFileSync('git', ['init', '-q', '-b', 'main', seed], { env: gitEnv });
execFileSync('sh', ['-c', 'echo "# company" > README.md && git add README.md && git commit -qm init'], { cwd: seed, env: gitEnv });
execFileSync('git', ['clone', '-q', '--bare', seed, join(repos, 'company.git')], { env: gitEnv });

const gw = await startGatewayStub({ verifier: v, projectRoot: repos });
const helper = '!f() { test "$1" = get && echo username=id-token && echo "password=$GITACL_ID_TOKEN"; }; f';
let n = 0;
// git tourne en asynchrone : la passerelle partage la boucle d'evenements de ce processus.
const gitClone = async (token) => {
  const dest = join(WORK, `clone-${++n}`);
  const child = spawn('git', ['-c', 'credential.helper=', '-c', `credential.helper=${helper}`, 'clone', '-q', `${gw.url}/company.git`, dest], {
    env: { ...gitEnv, GITACL_ID_TOKEN: token },
    stdio: ['ignore', 'ignore', 'pipe'],
  });
  let stderr = '';
  child.stderr.on('data', (d) => (stderr += d));
  const timer = setTimeout(() => child.kill(), 30_000);
  const status = await new Promise((resolve) => child.on('close', resolve));
  clearTimeout(timer);
  if (status !== 0) throw Object.assign(new Error(stderr), { code: `git_${status}` });
  if (!existsSync(join(dest, 'README.md'))) throw new Error('clone vide');
  return { kind: 'git', login: 'clone-ok' };
};
try {
  await check('git clone, jeton de bob en mot de passe', 'acceptee git:clone-ok', () => gitClone(bob.idToken));
  await check('git clone, jeton du compte de service', 'acceptee git:clone-ok', () => gitClone(sa.idToken));
  const expired = await browserLogin({ clientId: CLI_CLIENT, username: 'bob', claims: human('bob', '100000000000000000002', { iat: t - 7200, exp: t - 3600 }) });
  await check('git clone, jeton expire', 'refusee git_128', () => gitClone(expired.idToken));
  await check('git clone, sans jeton', 'refusee git_128', () => gitClone(''));
} finally {
  await gw.close();
}

// ---------------------------------------------------------------------------
const rows = results.map((r, i) => [String(i + 1), r.name, r.expected, `${r.got} ${r.detail}`.trim(), r.ok ? 'OK' : 'ECHEC']);
const head = ['#', 'cas', 'attendu', 'obtenu', 'verdict'];
const w = head.map((_, c) => Math.max(head[c].length, ...rows.map((r) => r[c].length)));
const line = (r) => `| ${r.map((c, i) => c.padEnd(w[i])).join(' | ')} |`;
console.log(line(head));
console.log(`|${w.map((x) => '-'.repeat(x + 2)).join('|')}|`);
rows.forEach((r) => console.log(line(r)));
const failed = results.filter((r) => !r.ok).length;
console.log(`\n${results.length - failed}/${results.length} cas conformes`);
process.exit(failed ? 1 : 0);
