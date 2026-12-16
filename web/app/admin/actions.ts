"use server";

import { revalidatePath } from "next/cache";
import { parseEnrollmentInput } from "@/lib/enrollment";
import { appUrl, sendEnrollmentEmail } from "@/lib/server/auth";
import { currentPlatformAdmin } from "@/lib/server/admin";
import { createEnrollment, renewEnrollment, revokeEnrollment } from "@/lib/server/enrollment";

// GitFacet admin console actions. Each one checks the caller again: a server action is a public
// POST endpoint, whatever page rendered the form.

export type EnrollState = { status: "idle" } | { status: "sent"; email: string; link: string; emailed: boolean } | { status: "error"; error: string };

const FORBIDDEN = "Not allowed.";

const enrollmentLink = async (id: string) => `${appUrl()}/enroll/${encodeURIComponent(id)}`;

async function email(to: string, link: string, inviter: { name: string; email: string }): Promise<boolean> {
  try {
    await sendEnrollmentEmail(to, link, inviter);
    return true;
  } catch (err) {
    console.error("admin: enrollment email failed", err instanceof Error ? err.message : "");
    return false;
  }
}

/** Enrolls a client: they may create an account and one workspace. */
export async function enrollClient(_prev: EnrollState, form: FormData): Promise<EnrollState> {
  const admin = await currentPlatformAdmin();
  if (!admin) return { status: "error", error: FORBIDDEN };
  const input = parseEnrollmentInput({ email: form.get("email"), note: form.get("note") });
  if (!input.ok) return { status: "error", error: input.error };
  const enrollment = await createEnrollment({ email: input.email, note: input.note, invitedBy: admin.email });
  const link = await enrollmentLink(enrollment.id);
  const emailed = await email(input.email, link, admin);
  console.info(`admin: ${admin.email} enrolled ${input.email}`);
  revalidatePath("/admin");
  return { status: "sent", email: input.email, link, emailed };
}

export type RowResult = { ok: true; message?: string } | { ok: false; error: string };

/** Sends the email again, with a fresh validity period. */
export async function resendEnrollment(id: string): Promise<RowResult> {
  const admin = await currentPlatformAdmin();
  if (!admin) return { ok: false, error: FORBIDDEN };
  const renewed = await renewEnrollment(id);
  if (renewed.status === "recorded") {
    revalidatePath("/admin");
    return { ok: true, message: "Its workspace was created after all: nothing to resend." };
  }
  if (renewed.status === "in_progress") return { ok: false, error: "A workspace is being created with it. Try again in a minute." };
  if (renewed.status !== "renewed") return { ok: false, error: "This enrollment was used or revoked." };
  const { enrollment } = renewed;
  const emailed = await email(enrollment.email, await enrollmentLink(enrollment.id), admin);
  revalidatePath("/admin");
  return emailed ? { ok: true, message: "Sent." } : { ok: false, error: "Email failed: copy the link instead." };
}

export async function revokeClientEnrollment(id: string): Promise<RowResult> {
  const admin = await currentPlatformAdmin();
  if (!admin) return { ok: false, error: FORBIDDEN };
  if (!(await revokeEnrollment(id))) return { ok: false, error: "This enrollment was already used or revoked." };
  console.info(`admin: ${admin.email} revoked enrollment ${id}`);
  revalidatePath("/admin");
  return { ok: true };
}
