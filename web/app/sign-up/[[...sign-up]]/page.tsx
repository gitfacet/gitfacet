import { Suspense } from "react";
import { redirect } from "next/navigation";
import { currentSession } from "@/lib/server/session";
import { enabledSocialProviders } from "@/lib/social-providers";
import { SignUpForm } from "@/components/auth/sign-up-form";

// Google availability is read per request (#183); never freeze it at image build time.
export const dynamic = "force-dynamic";

export default async function Page() {
  if (await currentSession()) redirect("/");
  return (
    <Suspense>
      <SignUpForm providers={enabledSocialProviders()} />
    </Suspense>
  );
}
