import Link from "next/link";
import { ArrowRight, Hourglass, MailCheck } from "lucide-react";
import { buttonVariants } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from "@/components/ui/card";

type Invitation = { id: string; workspaceName: string };

/**
 * Onboarding of an account that has no workspace and may not create one yet: a GitFacet admin
 * approves it first (/admin). An invitation from a team needs no approval. `invitations` is empty
 * until the email is verified, since they belong to whoever owns the address.
 */
export function WaitingForApproval({ email, emailVerified, invitations }: { email: string; emailVerified: boolean; invitations: Invitation[] }) {
  if (!emailVerified) {
    return (
      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            <MailCheck className="size-5" />
            Confirm your email address
          </CardTitle>
          <CardDescription>
            We need to know that <span className="font-medium break-all text-foreground">{email}</span> is yours before we can approve your account.
            Sign out from the account menu, then sign in with that address and choose &ldquo;Email me a sign-in code instead&rdquo;.
          </CardDescription>
        </CardHeader>
      </Card>
    );
  }
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Hourglass className="size-5" />
          Your account is waiting for approval
        </CardTitle>
        <CardDescription>
          Your email <span className="font-medium break-all text-foreground">{email}</span> is verified. During the beta, a GitFacet admin approves
          each account before it can create a workspace. We&apos;ll email you when yours is ready.
        </CardDescription>
      </CardHeader>
      {invitations.length > 0 && (
        <CardContent className="space-y-3">
          <p className="text-sm">You don&apos;t need to wait to join a team that invited you:</p>
          <ul className="divide-y rounded-lg border">
            {invitations.map((i) => (
              <li key={i.id} className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-sm">
                <span className="font-medium break-words">{i.workspaceName}</span>
                <Link href={`/accept-invitation/${encodeURIComponent(i.id)}`} className={buttonVariants({ size: "sm" })}>
                  View invitation
                  <ArrowRight />
                </Link>
              </li>
            ))}
          </ul>
        </CardContent>
      )}
      <CardFooter>
        <p className="text-sm text-muted-foreground">
          Want to tell us about your team?{" "}
          <Link href="/request-access" className="underline underline-offset-4 hover:text-foreground">
            Send us a note
          </Link>
          .
        </p>
      </CardFooter>
    </Card>
  );
}
