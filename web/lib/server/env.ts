import "server-only";
import { UnavailableError } from "@/lib/errors";

/** Required variable: if missing, 503 and an error line naming the variable, never its value. */
export function requireEnv(name: string): string {
  const v = process.env[name];
  if (!v) {
    console.error(`configuration : variable ${name} absente`);
    throw new UnavailableError(`${name} absente`);
  }
  return v;
}

export const githubApiUrl = () => process.env.GITHUB_API_URL || "https://api.github.com";
export const githubWebUrl = () => process.env.GITHUB_WEB_URL || "https://github.com";
export const gatewayUrl = () => (process.env.GITACL_PUBLIC_URL || "https://git.gitfacet.com").replace(/\/+$/, "");
export const appUrl = () => (process.env.APP_URL || "https://gitfacet.com").replace(/\/+$/, "");
