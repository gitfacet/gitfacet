import "server-only";
import { UnavailableError } from "@/lib/errors";

/** Variable obligatoire : absente → 503 et une ligne d'erreur qui nomme la variable, jamais sa valeur. */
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
