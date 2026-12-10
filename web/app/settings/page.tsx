import { redirectToActiveSettings } from "@/lib/server/settings-redirect";

export const dynamic = "force-dynamic";

/** /settings: settings of the active workspace (the workspace menu links here). */
export default async function SettingsPage() {
  await redirectToActiveSettings();
}
