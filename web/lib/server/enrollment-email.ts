import "server-only";
import type { Enrollment } from "@/lib/enrollment";
import { appUrl, sendEnrollmentEmail } from "./auth";

/** Link that lets the enrolled person create their account and their workspace. */
export const enrollmentLink = (id: string) => `${appUrl()}/enroll/${encodeURIComponent(id)}`;

/** Emails an enrollment's link. `false` when it could not be sent: the admin then shares the link. */
export async function emailEnrollment(enrollment: Pick<Enrollment, "id" | "email">, inviter: { name: string; email: string }): Promise<boolean> {
  try {
    await sendEnrollmentEmail(enrollment.email, enrollmentLink(enrollment.id), inviter);
    return true;
  } catch (err) {
    console.error("admin: enrollment email failed", err instanceof Error ? err.message : "");
    return false;
  }
}
