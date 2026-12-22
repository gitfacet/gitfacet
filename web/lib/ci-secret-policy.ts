import { directoryName, resolve, type RepoModel } from "./acl.ts";

export const SECRET_NAME = /^[A-Z][A-Z0-9_]{0,63}$/;
export const SECRET_QUOTA = 100;

export class StaleCiPublicKeyError extends Error {
  constructor() {
    super("stale CI public key");
    this.name = "StaleCiPublicKeyError";
  }
}

export function validSecretName(name: unknown): name is string {
  return typeof name === "string" && SECRET_NAME.test(name) && !name.startsWith("GITHUB_") && !name.startsWith("GITFACET_");
}

// Never let a declared secret or a workflow `env` configure the runner's loader, shell, HTTP
// client or Git transport. Same lists as server/crates/acl/src/workflow.rs.
const RESERVED_ENV_NAMES = new Set([
  "CI", "UID", "EUID", "PPID", "PATH", "HOME", "PWD", "OLDPWD", "SHLVL", "SHELLOPTS", "ENV", "IFS", "CDPATH", "PS4",
  "LANG", "LANGUAGE", "TMPDIR", "TZ", "LOCPATH", "CALLBACK_TOKEN", "ALL_PROXY", "FTP_PROXY", "HTTP_PROXY",
  "HTTPS_PROXY", "NO_PROXY",
]);
const RESERVED_ENV_PREFIXES = /^(?:FLY_|LD_|DYLD_|BASH|GIT_|CURL_|PYTHON|SSL_|LC_|MALLOC_|GCONV_|OPENSSL_)/;

/** A name a job may receive as an environment variable, from `env` or from a secret. */
export function safeJobEnvName(name: unknown): name is string {
  return validSecretName(name) && !RESERVED_ENV_NAMES.has(name) && !RESERVED_ENV_PREFIXES.test(name);
}

export function declaredSecrets(model: RepoModel, folder: string): string[] {
  return [...(model.perms[folder]?.folder.secrets_ci || [])];
}

export function humanFolderAdmin(model: RepoModel, folder: string, caller: { sub: string; emails: string[]; iss?: string }): boolean {
  if (!folder || folder === ".org" || folder.startsWith(".org/")) return false;
  const perm = model.perms[folder];
  if (!perm || perm.folder.inherit || perm.folder.grants.some((g) => g.principal === "@all")) return false;
  const me = directoryName(model.org, caller.sub, caller.emails, caller.iss);
  return !!me && (model.org.directory || []).some((entry) => entry.name === me && entry.type !== "service") && resolve(model, me, folder, "dir").role === "admin";
}
