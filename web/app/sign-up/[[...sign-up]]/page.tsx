import { Suspense } from "react";
import { redirect } from "next/navigation";
import { currentSession } from "@/lib/server/session";
import { enabledSocialProviders } from "@/lib/social-providers";
import { SignUpForm } from "@/components/auth/sign-up-form";
import { isInvitationRedirect } from "@/lib/request-access";

// Social-provider availability is read per request; never freeze it at image build time.
export const dynamic = "force-dynamic";

/**
 * Invite-only beta: account creation is offered from an invitation or enrollment link only
 * (`redirect_url=/accept-invitation/<id>` or `/enroll/<id>`). Everyone else is sent to the
 * request-access form. The server enforces the rule on its own (lib/server/auth.ts).
 */
export default async function Page({ searchParams }: { searchParams: Promise<Record<string, string | string[] | undefined>> }) {
  if (await currentSession()) redirect("/");
  const raw = (await searchParams).redirect_url;
  if (!isInvitationRedirect(typeof raw === "string" ? raw : null)) redirect("/request-access");
  return (
    <Suspense>
      <SignUpForm providers={enabledSocialProviders()} />
    </Suspense>
  );
}
