import { DeviceForm } from "@/components/oauth/device-form";
import { requireSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

/** Device authorization (RFC 8628) for `gfct auth login --device`. */
export default async function DevicePage({ searchParams }: { searchParams: Promise<{ user_code?: string }> }) {
  await requireSession();
  const { user_code } = await searchParams;
  return <DeviceForm initialCode={(user_code ?? "").slice(0, 32)} />;
}
