// DELETE /api/v1/admin/enrollments/<id>: revokes an enrollment that has no workspace yet.
import { apiError, apiJson } from "@/lib/api-v1-auth";
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { getEnrollment, revokeEnrollment } from "@/lib/server/enrollment";

export const dynamic = "force-dynamic";

export function DELETE(req: Request, { params }: { params: Promise<{ id: string }> }) {
  return withApiCaller(req, "platform-admin", async (admin) => {
    const { id } = await params;
    if (!(await getEnrollment(id))) return apiError(404, "not_found");
    if (!(await revokeEnrollment(id))) return apiError(409, "not_revocable", "This enrollment was already used or revoked.");
    console.info(`admin: ${admin.email} revoked enrollment ${id}`);
    return apiJson({ revoked: true });
  });
}
