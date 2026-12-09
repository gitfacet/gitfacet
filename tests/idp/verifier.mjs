// Verificateur de reference des jetons d'identite (ID tokens OIDC) pour git-acl.
//
// Il applique exactement les controles que la passerelle devra faire en production,
// sans aucun mode test : seule la configuration (emetteur, destinataires, domaine)
// change entre Google et le faux fournisseur. La cryptographie est deleguee a `jose`.
//
// Chaque refus porte un code stable (colonne « motif » du tableau des tests).

import { createRemoteJWKSet, jwtVerify, errors } from 'jose';

const GOOGLE_ISSUER = 'https://accounts.google.com';
// Format des identifiants accepte par docs/permissions.schema.json (sans le « @ » des groupes).
const LOGIN_RE = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

export class Rejected extends Error {
  constructor(code, detail) {
    super(`${code}${detail ? `: ${detail}` : ''}`);
    this.code = code;
  }
}

function parseList(value) {
  return String(value ?? '')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
}

function parseServiceAccounts(value) {
  // "email=login,email2=login2" ; dans le produit cette table vivrait dans .org/ (cf. rapport).
  const map = new Map();
  for (const pair of parseList(value)) {
    const [email, login] = pair.split('=').map((s) => s.trim());
    if (!email || !login) throw new Rejected('config', `entree OIDC_SERVICE_ACCOUNTS invalide: ${pair}`);
    map.set(email.toLowerCase(), login);
  }
  return map;
}

function requireHttps(url, what) {
  let u;
  try {
    u = new URL(url);
  } catch {
    throw new Rejected('config', `${what} n'est pas une URL: ${url}`);
  }
  if (u.protocol !== 'https:') throw new Rejected('config', `${what} doit etre en https: ${url}`);
  return u;
}

/**
 * Construit un verificateur a partir de la configuration de la passerelle.
 * Echoue (code `config`) si la configuration ou le document de decouverte est incoherent.
 */
export async function createVerifier(env) {
  const issuer = String(env.OIDC_ISSUER ?? GOOGLE_ISSUER).replace(/\/$/, '');
  requireHttps(issuer, 'OIDC_ISSUER');
  const audiences = parseList(env.OIDC_AUDIENCES);
  if (audiences.length === 0) throw new Rejected('config', 'OIDC_AUDIENCES est vide');
  const orgDomain = String(env.ORG_DOMAIN ?? '').trim().toLowerCase();
  if (!orgDomain) throw new Rejected('config', 'ORG_DOMAIN est vide');
  const serviceAccounts = parseServiceAccounts(env.OIDC_SERVICE_ACCOUNTS);
  const clockSkew = Number(env.OIDC_CLOCK_SKEW_SECONDS ?? 60);
  const maxLifetime = Number(env.OIDC_MAX_TOKEN_LIFETIME_SECONDS ?? 3600);
  const cooldown = Number(env.OIDC_JWKS_COOLDOWN_SECONDS ?? 30);

  // 1. Decouverte : le document doit annoncer exactement l'emetteur configure.
  const discoveryUrl = `${issuer}/.well-known/openid-configuration`;
  let discovery;
  try {
    const res = await fetch(discoveryUrl, { signal: AbortSignal.timeout(5000) });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    discovery = await res.json();
  } catch (e) {
    throw new Rejected('config', `decouverte injoignable (${discoveryUrl}): ${e.message}`);
  }
  if (discovery.issuer !== issuer) {
    throw new Rejected('config', `la decouverte annonce l'emetteur ${discovery.issuer}, attendu ${issuer}`);
  }
  const jwksUrl = requireHttps(discovery.jwks_uri, 'jwks_uri');

  // 2. Cles publiques : cache en memoire, rechargement si un `kid` inconnu arrive (rotation).
  const jwks = createRemoteJWKSet(jwksUrl, {
    cooldownDuration: cooldown * 1000,
    cacheMaxAge: 10 * 60 * 1000,
    timeoutDuration: 5000,
  });

  // Google emet aussi l'emetteur sans schema ; on ne l'accepte que pour Google.
  const issuers = issuer === GOOGLE_ISSUER ? [GOOGLE_ISSUER, 'accounts.google.com'] : [issuer];

  async function verify(token, { nonce } = {}) {
    if (typeof token !== 'string' || token.split('.').length !== 3) {
      throw new Rejected('format', 'pas un JWS compact');
    }
    let payload;
    try {
      ({ payload } = await jwtVerify(token, jwks, {
        algorithms: ['RS256'], // seul algorithme annonce par Google ; exclut `none` et HS256
        issuer: issuers,
        audience: audiences,
        clockTolerance: clockSkew,
        requiredClaims: ['iss', 'aud', 'sub', 'exp', 'iat'],
      }));
    } catch (e) {
      if (e instanceof errors.JWTExpired) throw new Rejected('exp', 'jeton expire');
      if (e instanceof errors.JWTClaimValidationFailed) throw new Rejected(e.claim, e.message);
      if (e instanceof errors.JWKSNoMatchingKey) throw new Rejected('cle_inconnue', e.message);
      if (e instanceof errors.JWSSignatureVerificationFailed) throw new Rejected('signature', e.message);
      if (e instanceof errors.JOSEAlgNotAllowed) throw new Rejected('alg', e.message);
      if (e instanceof errors.JOSEError) throw new Rejected('format', `${e.code}: ${e.message}`);
      throw e;
    }

    const now = Math.floor(Date.now() / 1000);
    // 3. Destinataire unique : un jeton destine a plusieurs services est refuse.
    if (Array.isArray(payload.aud) && payload.aud.length !== 1) {
      throw new Rejected('aud', 'plusieurs destinataires');
    }
    // 4. Dates coherentes : emis dans le passe, duree de vie bornee comme chez Google (1 h).
    if (!Number.isInteger(payload.iat) || payload.iat > now + clockSkew) {
      throw new Rejected('iat', 'emis dans le futur');
    }
    if (payload.exp - payload.iat > maxLifetime) {
      throw new Rejected('duree', `duree de vie ${payload.exp - payload.iat}s > ${maxLifetime}s`);
    }
    // 5. Rejeu cote navigateur : le nonce de la session doit correspondre.
    if (nonce !== undefined && payload.nonce !== nonce) throw new Rejected('nonce', 'nonce different');

    // 6. Email present et verifie (Google peut l'envoyer en booleen ou en chaine).
    const email = typeof payload.email === 'string' ? payload.email.trim().toLowerCase() : '';
    if (!email) throw new Rejected('email', 'email absent (scope email non demande ?)');
    if (payload.email_verified !== true && payload.email_verified !== 'true') {
      throw new Rejected('email_verified', 'email non verifie');
    }
    const at = email.lastIndexOf('@');
    const local = email.slice(0, at);
    const emailDomain = email.slice(at + 1);

    // 7a. Compte de service (agent) : pas de `hd` chez Google ; seule une liste explicite est admise.
    if (payload.hd === undefined && serviceAccounts.has(email)) {
      return { kind: 'agent', login: serviceAccounts.get(email), sub: payload.sub, email };
    }
    // 7b. Humain : `hd` (domaine Workspace signe par Google) doit valoir ORG_DOMAIN.
    if (payload.hd === undefined) throw new Rejected('hd', 'hd absent (compte hors Workspace ou agent non liste)');
    if (String(payload.hd).toLowerCase() !== orgDomain) throw new Rejected('hd', `hd=${payload.hd}`);
    // 8. Correspondance email -> identifiant : domaine principal uniquement, partie locale.
    if (emailDomain !== orgDomain) throw new Rejected('email_domaine', `email en ${emailDomain}`);
    if (!LOGIN_RE.test(local)) throw new Rejected('login', `partie locale invalide: ${local}`);
    return { kind: 'human', login: local, sub: payload.sub, email };
  }

  return { verify, issuer, discovery };
}
