import { Suspense } from "react";
import { redirect } from "next/navigation";
import { auth } from "@clerk/nextjs/server";
import { SignInForm } from "@/components/auth/sign-in-form";

export default async function Page() {
  // Already signed in: nothing to do here.
  if ((await auth()).userId) redirect("/");
  return (
    <Suspense>
      <SignInForm />
    </Suspense>
  );
}
