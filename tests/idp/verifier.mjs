// Reference OIDC ID token verifier for git-acl.
//
// Enforces the exact checks the gateway must run in production, with no test mode:
// only configuration (issuer, audiences, domain) changes between Google and the mock
// provider. Cryptography is delegated to `jose`.
//
// Every rejection carries a stable error code (checked in the test suite table).

import { createRemoteJWKSet, jwtVerify, errors } from 'jose';

const GOOGLE_ISSUER = 'https://accounts.google.com';
// Login format accepted by docs/permissions.schema.json (without the '@' group prefix).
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
  // "email=login,email2=login2"; in the product this table would live in .org/ (see report).
  const map = new Map();
  for (const pair of parseList(value)) {
    const [email, login] = pair.split('=').map((s) => s.trim());
    if (!email || !login) throw new Rejected('config', `invalid OIDC_SERVICE_ACCOUNTS entry: ${pair}`);
    map.set(email.toLowerCase(), login);
  }
  return map;
}

function requireHttps(url, what) {
  let u;
  try {
    u = new URL(url);
  } catch {
    throw new Rejected('config', `${what} is not a URL: ${url}`);
  }
  if (u.protocol !== 'https:') throw new Rejected('config', `${what} must use https: ${url}`);
  return u;
}

/**
 * Builds a verifier from gateway configuration.
 * Fails (code `config`) if configuration or the discovery document is inconsistent.
 */
export async function createVerifier(env) {
  const issuer = String(env.OIDC_ISSUER ?? GOOGLE_ISSUER).replace(/\/$/, '');
  requireHttps(issuer, 'OIDC_ISSUER');
  const audiences = parseList(env.OIDC_AUDIENCES);
  if (audiences.length === 0) throw new Rejected('config', 'OIDC_AUDIENCES is empty');
  const orgDomain = String(env.ORG_DOMAIN ?? '').trim().toLowerCase();
  if (!orgDomain) throw new Rejected('config', 'ORG_DOMAIN is empty');
  const serviceAccounts = parseServiceAccounts(env.OIDC_SERVICE_ACCOUNTS);
  const clockSkew = Number(env.OIDC_CLOCK_SKEW_SECONDS ?? 60);
  const maxLifetime = Number(env.OIDC_MAX_TOKEN_LIFETIME_SECONDS ?? 3600);
  const cooldown = Number(env.OIDC_JWKS_COOLDOWN_SECONDS ?? 30);

  // 1. Discovery: the document must advertise the exact configured issuer.
  const discoveryUrl = `${issuer}/.well-known/openid-configuration`;
  let discovery;
  try {
    const res = await fetch(discoveryUrl, { signal: AbortSignal.timeout(5000) });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    discovery = await res.json();
  } catch (e) {
    throw new Rejected('config', `discovery unreachable (${discoveryUrl}): ${e.message}`);
  }
  if (discovery.issuer !== issuer) {
    throw new Rejected('config', `discovery advertises issuer ${discovery.issuer}, expected ${issuer}`);
  }
  const jwksUrl = requireHttps(discovery.jwks_uri, 'jwks_uri');

  // 2. Public keys: cached in memory, reloaded when an unknown `kid` arrives (rotation).
  const jwks = createRemoteJWKSet(jwksUrl, {
    cooldownDuration: cooldown * 1000,
    cacheMaxAge: 10 * 60 * 1000,
    timeoutDuration: 5000,
  });

  // Google also emits the issuer without scheme; accept that only for Google.
  const issuers = issuer === GOOGLE_ISSUER ? [GOOGLE_ISSUER, 'accounts.google.com'] : [issuer];

  async function verify(token, { nonce } = {}) {
    if (typeof token !== 'string' || token.split('.').length !== 3) {
      throw new Rejected('format', 'not a compact JWS');
    }
    let payload;
    try {
      ({ payload } = await jwtVerify(token, jwks, {
        algorithms: ['RS256'], // only algorithm advertised by Google; excludes `none` and HS256
        issuer: issuers,
        audience: audiences,
        clockTolerance: clockSkew,
        requiredClaims: ['iss', 'aud', 'sub', 'exp', 'iat'],
      }));
    } catch (e) {
      if (e instanceof errors.JWTExpired) throw new Rejected('exp', 'token expired');
      if (e instanceof errors.JWTClaimValidationFailed) throw new Rejected(e.claim, e.message);
      if (e instanceof errors.JWKSNoMatchingKey) throw new Rejected('unknown_key', e.message);
      if (e instanceof errors.JWSSignatureVerificationFailed) throw new Rejected('signature', e.message);
      if (e instanceof errors.JOSEAlgNotAllowed) throw new Rejected('alg', e.message);
      if (e instanceof errors.JOSEError) throw new Rejected('format', `${e.code}: ${e.message}`);
      throw e;
    }

    const now = Math.floor(Date.now() / 1000);
    // 3. Single audience: a token meant for multiple services is rejected.
    if (Array.isArray(payload.aud) && payload.aud.length !== 1) {
      throw new Rejected('aud', 'multiple audiences');
    }
    // 4. Coherent timestamps: issued in the past, bounded lifetime like Google (1h).
    if (!Number.isInteger(payload.iat) || payload.iat > now + clockSkew) {
      throw new Rejected('iat', 'issued in the future');
    }
    if (payload.exp - payload.iat > maxLifetime) {
      throw new Rejected('lifetime', `lifetime ${payload.exp - payload.iat}s > ${maxLifetime}s`);
    }
    // 5. Browser replay protection: session nonce must match.
    if (nonce !== undefined && payload.nonce !== nonce) throw new Rejected('nonce', 'nonce mismatch');

    // 6. Email present and verified (Google may send it as boolean or string).
    const email = typeof payload.email === 'string' ? payload.email.trim().toLowerCase() : '';
    if (!email) throw new Rejected('email', 'missing email (email scope not requested?)');
    if (payload.email_verified !== true && payload.email_verified !== 'true') {
      throw new Rejected('email_verified', 'unverified email');
    }
    const at = email.lastIndexOf('@');
    const local = email.slice(0, at);
    const emailDomain = email.slice(at + 1);

    // 7a. Service account (agent): no `hd` from Google; only an explicit allowlist is accepted.
    if (payload.hd === undefined && serviceAccounts.has(email)) {
      return { kind: 'agent', login: serviceAccounts.get(email), sub: payload.sub, email };
    }
    // 7b. Human: `hd` (Google-signed Workspace domain) must equal ORG_DOMAIN.
    if (payload.hd === undefined) throw new Rejected('hd', 'missing hd (non-Workspace account or unlisted agent)');
    if (String(payload.hd).toLowerCase() !== orgDomain) throw new Rejected('hd', `hd=${payload.hd}`);
    // 8. Email -> login mapping: primary domain only, local part.
    if (emailDomain !== orgDomain) throw new Rejected('email_domain', `email in ${emailDomain}`);
    if (!LOGIN_RE.test(local)) throw new Rejected('login', `invalid local part: ${local}`);
    return { kind: 'human', login: local, sub: payload.sub, email };
  }

  return { verify, issuer, discovery };
}
