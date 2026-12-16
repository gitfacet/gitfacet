import { Suspense } from "react";
import { redirect } from "next/navigation";
import { currentSession } from "@/lib/server/session";
import { enabledSocialProviders } from "@/lib/social-providers";
import { SignInForm } from "@/components/auth/sign-in-form";

// Social-provider availability is read per request; never freeze it at image build time.
export const dynamic = "force-dynamic";

export default async function Page() {
  // Already signed in: nothing to do here.
  if ((await currentSession())) redirect("/");
  return (
    <Suspense>
      <SignInForm providers={enabledSocialProviders()} />
    </Suspense>
  );
}
