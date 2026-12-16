import type { Metadata } from "next";
import { RequestAccessForm } from "@/components/auth/request-access-form";

export const metadata: Metadata = {
  title: "Request access · GitFacet",
  description: "GitFacet is in beta. Leave your email and we'll reach out as we open new workspaces.",
};

/** Public: GitFacet is invite-only during the beta, so "Create a workspace" leads here. */
export default function RequestAccessPage() {
  return <RequestAccessForm />;
}
