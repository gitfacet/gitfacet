import type { Metadata } from "next";
import { RequestAccessForm } from "@/components/auth/request-access-form";

export const metadata: Metadata = {
  title: "Request access · GitFacet",
  description: "GitFacet is in beta. Leave your email and we'll reach out as we open new workspaces.",
};

/** Public: a note to the GitFacet team, with or without an account. Creating one is at /sign-up. */
export default function RequestAccessPage() {
  return <RequestAccessForm />;
}
