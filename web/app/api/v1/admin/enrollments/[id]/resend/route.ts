// POST /api/v1/admin/enrollments/<id>/resend: a fresh validity period, and the email again.
import { apiError, apiJson } from "@/lib/api-v1-auth";
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { enrollmentJson } from "@/lib/server/api-v1-views";
import { getEnrollment, renewEnrollment } from "@/lib/server/enrollment";
import { emailEnrollment, enrollmentLink } from "@/lib/server/enrollment-email";

export const dynamic = "force-dynamic";

export function POST(req: Request, { params }: { params: Promise<{ id: string }> }) {
  return withApiCaller(req, "platform-admin", async (admin) => {
    const { id } = await params;
    if (!(await getEnrollment(id))) return apiError(404, "not_found");
    const renewed = await renewEnrollment(id);
    if (renewed.status === "in_progress") return apiError(409, "in_progress", "A workspace is being created with it. Try again in a minute.");
    if (renewed.status !== "renewed") return apiError(409, "not_renewable", "This enrollment was used or revoked.");
    const { enrollment } = renewed;
    const emailed = await emailEnrollment(enrollment, admin);
    return apiJson({ enrollment: enrollmentJson(enrollment), link: enrollmentLink(id), emailed });
  });
}
