import { redirectToActiveSettings } from "@/lib/server/settings-redirect";

export const dynamic = "force-dynamic";

/** /team: moved to /<workspace>/settings/team. Kept for old links and the onboarding's last step. */
export default async function TeamPage() {
  await redirectToActiveSettings("team");
}
