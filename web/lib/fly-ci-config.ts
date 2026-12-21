export const FLY_ORG = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
export type FlyCiConfig = {
  mode: "fly" | "mock" | "disabled";
  token: string;
  org: string;
  image: string;
  apiUrl: string;
  region?: string;
  audience: string;
};

export function flyAudience(env: NodeJS.ProcessEnv | Record<string, string | undefined>) {
  return env.FLY_CI_OIDC_AUDIENCE?.trim() || env.GITHUB_CI_OIDC_AUDIENCE?.trim() ||
    env.GITFACET_CI_OIDC_AUDIENCE?.trim() || "gitfacet-ci";
}

export function parseFlyCiConfig(env: Record<string, string | undefined> = process.env): FlyCiConfig {
  const token = env.FLY_API_TOKEN?.trim() || "";
  const mode = env.FLY_CI_MODE?.trim() ||
    (token && env.FLY_CI_ORG?.trim() && env.FLY_CI_RUNNER_IMAGE?.trim() ? "fly" : "disabled");
  if (mode !== "fly" && mode !== "mock" && mode !== "disabled") throw new Error("Invalid FLY_CI_MODE");
  if (mode === "mock" && env.NODE_ENV === "production") throw new Error("Mock Fly CI is unavailable in production");
  const org = env.FLY_CI_ORG?.trim() || (mode === "mock" ? "mock-ci" : "");
  const image = env.FLY_CI_RUNNER_IMAGE?.trim() || (mode === "mock" ? "local/ci-runner:v1" : "");
  if (mode === "fly" && !(org && image && token)) throw new Error("Incomplete Fly CI configuration");
  if (org && !FLY_ORG.test(org)) throw new Error("Invalid FLY_CI_ORG");
  if (image && !/^(?:[a-z0-9.-]+(?::\d+)?\/)?(?:[a-z0-9][a-z0-9._-]*\/)*[a-z0-9][a-z0-9._-]*(?::(?!latest$)[\w][\w.-]{0,127}|@sha256:[a-f0-9]{64})$/.test(image)) {
    throw new Error("FLY_CI_RUNNER_IMAGE requires a version tag or SHA-256 digest");
  }
  const api = new URL(env.FLY_CI_API_URL?.trim() || "https://api.machines.dev/v1");
  const local = env.NODE_ENV !== "production" && ["127.0.0.1", "localhost", "[::1]"].includes(api.hostname);
  if ((api.protocol !== "https:" && !(local && api.protocol === "http:")) || api.search || api.hash || api.username || api.password) {
    throw new Error("Invalid FLY_CI_API_URL");
  }
  const region = env.FLY_CI_REGION?.trim() || undefined;
  if (region && !/^[a-z0-9]{3}$/.test(region)) throw new Error("Invalid FLY_CI_REGION");
  return { mode, token, org, image, region, apiUrl: api.href.replace(/\/+$/, ""), audience: flyAudience(env) };
}

// Settings must remain accessible to admins even when the managed backend is misconfigured.
export function managedFlyAvailable(env: Record<string, string | undefined> = process.env): boolean {
  try {
    return parseFlyCiConfig(env).mode !== "disabled";
  } catch {
    return false;
  }
}
