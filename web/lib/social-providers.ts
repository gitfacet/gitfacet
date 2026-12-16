// Social sign-in providers ("Continue with Google" and "Continue with GitHub"). One decision, read
// from the server's real configuration, drives both what Better Auth registers and which buttons the sign-in and sign-up
// pages show: an environment without a Google client simply offers email sign-in, instead of a
// button that answers "Provider not found" (#183). Only the yes/no reaches the browser, never the
// client id or secret.

type Env = Record<string, string | undefined>;

export type GoogleProviderConfig = { clientId: string; clientSecret: string };
export type GithubProviderConfig = { clientId: string; clientSecret: string };

/** Which social providers the server has configured; safe to pass to client components. */
export type SocialProviders = { google: boolean; github: boolean };

function value(env: Env, name: string): string | undefined {
  const v = env[name]?.trim();
  return v ? v : undefined;
}

/** Google's Better Auth settings, or null unless both GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET are set. */
export function googleProvider(env: Env = process.env): GoogleProviderConfig | null {
  const clientId = value(env, "GOOGLE_CLIENT_ID");
  const clientSecret = value(env, "GOOGLE_CLIENT_SECRET");
  return clientId && clientSecret ? { clientId, clientSecret } : null;
}

/** GitHub's Better Auth settings, or null unless both GITHUB_OAUTH_CLIENT_ID and GITHUB_OAUTH_CLIENT_SECRET are set. */
export function githubProvider(env: Env = process.env): GithubProviderConfig | null {
  const clientId = value(env, "GITHUB_OAUTH_CLIENT_ID");
  const clientSecret = value(env, "GITHUB_OAUTH_CLIENT_SECRET");
  return clientId && clientSecret ? { clientId, clientSecret } : null;
}

/** The `socialProviders` option given to Better Auth. */
export function socialProvidersConfig(env: Env = process.env): { google?: GoogleProviderConfig; github?: GithubProviderConfig } {
  const google = googleProvider(env);
  const github = githubProvider(env);
  return { ...(google ? { google } : {}), ...(github ? { github } : {}) };
}

/** Booleans only: which "Continue with …" buttons the auth pages may show. */
export function enabledSocialProviders(env: Env = process.env): SocialProviders {
  return { google: googleProvider(env) !== null, github: githubProvider(env) !== null };
}
