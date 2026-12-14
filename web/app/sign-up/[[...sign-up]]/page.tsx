import { Suspense } from "react";
import { redirect } from "next/navigation";
import { currentSession } from "@/lib/server/session";
import { SignUpForm } from "@/components/auth/sign-up-form";

export default async function Page() {
  if (await currentSession()) redirect("/");
  return (
    <Suspense>
      <SignUpForm />
    </Suspense>
  );
}
