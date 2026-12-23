import type { BackupStatus } from "./backup-store.ts";

/** One sentence on where a backup stands, for admins. */
export function backupStatusText(b: BackupStatus): string {
  if (!b.active) return "Paused. Check the repository and GitHub installation.";
  if (b.running) return b.lastSuccessAt ? "Checking backup…" : "Copying main to GitHub for the first time…";
  if (b.queued) return "Queued for backup";
  switch (b.lastError) {
    case "diverged": return "The backup has different commits. Review both histories before retrying.";
    case "identity": return "Check the destination, owner, branch and private visibility.";
    case "access": return "Paused. The admin who set up this backup can no longer read every file. Someone who can must set it up again.";
    case "unavailable": return "Backup failed. GitFacet will retry automatically.";
  }
  return b.lastSuccessAt ? "Backup verified" : "Waiting for the first check";
}
