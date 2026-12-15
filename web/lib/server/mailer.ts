import "server-only";
import nodemailer, { type Transporter } from "nodemailer";
import { smtpConfig, type EmailMessage, type SmtpConfig } from "@/lib/email";

let cached: { config: SmtpConfig; transport: Transporter } | null | undefined;

function smtp() {
  if (cached === undefined) {
    const config = smtpConfig();
    cached = config
      ? {
          config,
          transport: nodemailer.createTransport({
            host: config.host,
            port: config.port,
            secure: config.secure,
            requireTLS: !config.secure,
            auth: { user: config.user, pass: config.password },
          }),
        }
      : null;
  }
  return cached;
}

/** True when SMTP_PASSWORD is set: emails go through the SMTP relay (Resend by default). */
export const smtpEnabled = () => smtp() !== null;

/** Sends one email through the SMTP relay. Throws when SMTP is not configured or the relay refuses it. */
export async function sendSmtp(to: string, message: EmailMessage): Promise<void> {
  const s = smtp();
  if (!s) throw new Error("email unavailable: SMTP is not configured");
  await s.transport.sendMail({ from: s.config.from, to, subject: message.subject, text: message.text, html: message.html });
}
