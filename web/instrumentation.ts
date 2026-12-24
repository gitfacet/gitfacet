export async function register() {
  if (process.env.NEXT_RUNTIME === "nodejs" && process.env.NODE_ENV === "production" && process.env.DATABASE_URL) {
    if (process.env.GITHUB_STORAGE_MODE !== "disabled" && process.env.GITHUB_STORAGE_APP_ID) {
      const { startBackups } = await import("./lib/server/github-backup");
      startBackups();
    }
    const { startCiMaintenance } = await import("./lib/server/ci-maintenance");
    startCiMaintenance();
  }
}
