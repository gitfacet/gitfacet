import { Suspense } from "react";
import { redirect } from "next/navigation";
import { auth } from "@clerk/nextjs/server";
import { SignUpForm } from "@/components/auth/sign-up-form";

export default async function Page({ searchParams }: { searchParams: Promise<{ __clerk_ticket?: string }> }) {
  // Already signed in: go to the app, unless this is an invitation link to accept.
  if ((await auth()).userId && !(await searchParams).__clerk_ticket) redirect("/");
  return (
    <Suspense>
      <SignUpForm />
    </Suspense>
  );
}
