"use client";

export type FormState =
  | { status: "idle" }
  | { status: "sent" }
  | { status: "error"; error: string; field?: "email" | "message"; values: { email: string; message: string; reason: string } };

export function publicForm(kind: "access" | "pricing") {
  return async (_previous: FormState, data: FormData): Promise<FormState> => {
    const value = (name: string) => String(data.get(name) ?? "");
    const values = { email: value("email"), message: value("message"), reason: value("reason") };
    const body = new URLSearchParams({ form: kind, website: value("website"), ...values });
    try {
      const response = await fetch("/api/forms", { method: "POST", body });
      const result = await response.json();
      if (response.ok && result.status === "sent") return { status: "sent" };
      if (result.status === "error" && typeof result.error === "string")
        return { status: "error", error: result.error, field: result.field, values };
    } catch {
      // Preserve the submitted values across network and upstream failures.
    }
    return { status: "error", error: "We couldn't record your request. Please try again later.", values };
  };
}

export const requestAccess = publicForm("access");
export const requestBusinessContact = publicForm("pricing");
