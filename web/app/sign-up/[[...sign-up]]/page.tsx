import { Suspense } from "react";
import { redirect } from "next/navigation";
import { currentSession } from "@/lib/server/session";
import { enabledSocialProviders } from "@/lib/social-providers";
import { SignUpForm } from "@/components/auth/sign-up-form";

// Social-provider availability is read per request; never freeze it at image build time.
export const dynamic = "force-dynamic";

/** Open to everyone. A new account then waits for a GitFacet admin before it can create a workspace. */
export default async function Page() {
  if (await currentSession()) redirect("/");
  return (
    <Suspense>
      <SignUpForm providers={enabledSocialProviders()} />
    </Suspense>
  );
}
