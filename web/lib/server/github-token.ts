import "server-only";
import type { Workspace } from "@/lib/repo-token";

/**
 * Jeton GitHub pour le dépôt du workspace.
 * Pour l'instant seuls des dépôts publics sont servis : aucun jeton.
 * À venir : jeton d'installation de l'App GitHub (`githubAppInstallationId`).
 */
export async function getRepoToken(ws: Workspace): Promise<string | null> {
  if (ws.githubAppInstallationId != null) {
    throw new Error("GitHub App installation tokens are not implemented yet");
  }
  return null;
}
