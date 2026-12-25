// GitFacet admins only. GET lists enrollments; POST { email, note?, notify? } makes one.
import { apiError, apiJson } from "@/lib/api-v1-auth";
import { parseEnrollmentInput } from "@/lib/enrollment";
import { invalidBody, readApiBody, withApiCaller } from "@/lib/server/api-v1-auth";
import { enrollmentJson } from "@/lib/server/api-v1-views";
import { createEnrollment, listEnrollments } from "@/lib/server/enrollment";
import { emailEnrollment, enrollmentLink } from "@/lib/server/enrollment-email";

export const dynamic = "force-dynamic";

export function GET(req: Request) {
  return withApiCaller(req, "platform-admin", async () => apiJson({ enrollments: (await listEnrollments()).map(enrollmentJson) }));
}

export function POST(req: Request) {
  return withApiCaller(req, "platform-admin", async (admin) => {
    const body = await readApiBody(req);
    if (!body) return invalidBody();
    const input = parseEnrollmentInput(body);
    if (!input.ok) return apiError(400, "invalid_request", input.error);
    const { notify = true } = body;
    if (typeof notify !== "boolean") return apiError(400, "invalid_request", "`notify` must be true or false.");
    const enrollment = await createEnrollment({ email: input.email, note: input.note, invitedBy: admin.email });
    const emailed = notify && (await emailEnrollment(enrollment, admin));
    console.info(`admin: ${admin.email} enrolled ${input.email}`);
    return apiJson({ enrollment: enrollmentJson(enrollment), link: enrollmentLink(enrollment.id), emailed }, 201);
  });
}
