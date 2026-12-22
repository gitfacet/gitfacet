import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo, RunnerRepoNotFoundError } from "./ci-runners.ts";
import { validSecretName } from "./ci-secret-policy.ts";
import { FLY_ORG, type FlyCiConfig } from "./fly-ci-config.ts";

export function deriveFlySecretApp(workspaceId: string, repoId: string, folder: string) {
  return "gfct-" + deriveSecretRunnerRepo(workspaceId, repoId, folder);
}
export function deriveFlyNoSecretApp(workspaceId: string, repoId: string) {
  return "gfct-" + deriveNoSecretRunnerRepo(workspaceId, repoId);
}

// Process secrets are present before the first instruction of the runner. Never
// let a declaration configure its loader, shell, HTTP client or Git transport.
const reservedNames = new Set([
  "CI", "PATH", "HOME", "PWD", "OLDPWD", "SHLVL", "SHELLOPTS", "ENV", "IFS", "CDPATH", "PS4",
  "LANG", "LANGUAGE", "TMPDIR", "TZ", "LOCPATH", "CALLBACK_TOKEN", "ALL_PROXY", "HTTP_PROXY",
  "HTTPS_PROXY", "NO_PROXY",
]);
const reservedPrefixes = /^(?:FLY_|LD_|DYLD_|BASH|GIT_|CURL_|PYTHON|SSL_|LC_|MALLOC_|GCONV_|OPENSSL_)/;

export function safeFlySecret(name: string) {
  return validSecretName(name) && !reservedNames.has(name) && !reservedPrefixes.test(name);
}

export type LaunchInput = {
  jobId: string; image: string; audience: string; ciUrl: string; noSecret: boolean;
  allowlist: readonly string[]; minSecretsVersion?: number;
};

function appPath(app: string) {
  if (!/^gfct-ci-[a-f0-9]{24}$/.test(app)) throw new Error("Invalid Fly CI app");
  return "/apps/" + app;
}

export function createFlyCiClient(config: Pick<FlyCiConfig, "token" | "apiUrl" | "region"> & { fetch?: typeof fetch }) {
  async function request(method: string, path: string, data?: unknown) {
    const response = await (config.fetch ?? fetch)(config.apiUrl + path, {
      method, redirect: "error", cache: "no-store", signal: AbortSignal.timeout(30_000),
      headers: { Authorization: "Bearer " + config.token, "Content-Type": "application/json", "Cache-Control": "no-store" },
      body: data === undefined ? undefined : JSON.stringify(data),
    });
    if (response.status === 404) throw new RunnerRepoNotFoundError();
    if (!response.ok) throw Object.assign(new Error("Fly CI request failed"), { status: response.status });
    return response;
  }

  return {
    async ensureApp(app: string, org: string) {
      const path = appPath(app);
      if (!FLY_ORG.test(org)) throw new Error("Invalid Fly CI organization");
      try { await request("POST", "/apps", { app_name: app, org_slug: org }); }
      catch (error) {
        const status = (error as { status?: number }).status;
        if (status !== 409 && status !== 422) throw error;
        const existing = await (await request("GET", path)).json();
        if (existing.organization?.slug !== org || (existing.name && existing.name !== app)) {
          throw new Error("Fly CI app ownership mismatch");
        }
      }
    },
    async listSecrets(app: string): Promise<string[]> {
      const { secrets } = await (await request("GET", appPath(app) + "/secrets")).json();
      if (!Array.isArray(secrets) || secrets.some(s => typeof s?.name !== "string")) throw new Error("Invalid Fly secret metadata");
      return secrets.map(s => s.name);
    },
    async setSecret(app: string, name: string, value: string) {
      if (!safeFlySecret(name)) throw new Error("Reserved Fly CI variable");
      const { version } = await (await request("POST", appPath(app) + "/secrets/" + name, { value })).json();
      if (!Number.isSafeInteger(version) || version < 0) throw new Error("Invalid Fly secret version");
      return { version: version as number };
    },
    async deleteSecret(app: string, name: string): Promise<{ version?: number }> {
      if (!validSecretName(name)) throw new Error("Invalid Fly secret name");
      const response = await request("DELETE", appPath(app) + "/secrets/" + name);
      if (response.status === 204) return {};
      const parsed = await response.json().catch(() => null) as { version?: unknown } | null;
      return Number.isSafeInteger(parsed?.version) && (parsed!.version as number) >= 0 ? { version: parsed!.version as number } : {};
    },
    async launchMachine(app: string, input: LaunchInput) {
      const names = input.noSecret ? [] : input.allowlist;
      if (!names.every(safeFlySecret)) throw new Error("Reserved Fly CI variable");
      const response = await request("POST", appPath(app) + "/machines", {
        region: config.region, skip_secrets: input.noSecret, min_secrets_version: input.minSecretsVersion,
        config: {
          image: input.image, auto_destroy: true, restart: { policy: "no" },
          guest: { cpu_kind: "shared", cpus: 1, memory_mb: 512 },
          env: { GITFACET_CI_URL: input.ciUrl, GITFACET_JOB_ID: input.jobId, GITFACET_OIDC_AUDIENCE: input.audience },
          processes: [{ name: "ci", ignore_app_secrets: true, secrets: names.map(name => ({ env_var: name, name })) }],
        },
      });
      const { id } = await response.json();
      if (typeof id !== "string" || !id.trim()) throw new Error("Missing Fly machine ID");
      return { machineId: id };
    },
  };
}
