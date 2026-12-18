export async function register() {
  if (process.env.NEXT_RUNTIME === "nodejs" && process.env.NODE_ENV === "production" &&
      process.env.DATABASE_URL && process.env.FACET_SYNC_ENCRYPTION_KEY) {
    const { startFacetSync } = await import("./lib/server/facet-sync");
    startFacetSync();
  }
  if (process.env.NEXT_RUNTIME === "nodejs" && process.env.NODE_ENV === "production" &&
      process.env.DATABASE_URL && process.env.GITHUB_STORAGE_MODE !== "disabled" && process.env.GITHUB_STORAGE_APP_ID) {
    const { startBackups } = await import("./lib/server/github-backup");
    startBackups();
  }
}
