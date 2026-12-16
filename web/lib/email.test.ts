import { test } from "node:test";
import assert from "node:assert/strict";
import { enrollmentEmail, invitationEmail, otpEmail, smtpConfig } from "./email.ts";

test("smtpConfig: disabled without SMTP_PASSWORD", () => {
  assert.equal(smtpConfig({}), null);
  assert.equal(smtpConfig({ EMAIL_FROM: "a@b.c", SMTP_HOST: "smtp.resend.com" }), null);
});

test("smtpConfig: Resend defaults", () => {
  assert.deepEqual(smtpConfig({ SMTP_PASSWORD: "re_x", EMAIL_FROM: "GitFacet <no-reply@gitfacet.com>" }), {
    host: "smtp.resend.com",
    port: 465,
    secure: true,
    user: "resend",
    password: "re_x",
    from: "GitFacet <no-reply@gitfacet.com>",
  });
});

test("smtpConfig: STARTTLS port and overrides", () => {
  const c = smtpConfig({ SMTP_PASSWORD: "p", EMAIL_FROM: "x@y.z", SMTP_PORT: "587", SMTP_HOST: "smtp.example.com", SMTP_USER: "u" });
  assert.equal(c?.secure, false);
  assert.equal(c?.port, 587);
  assert.equal(c?.host, "smtp.example.com");
  assert.equal(c?.user, "u");
});

test("smtpConfig: EMAIL_FROM required, bad port refused, password never in the error", () => {
  assert.throws(() => smtpConfig({ SMTP_PASSWORD: "re_secret" }), (e: Error) => /EMAIL_FROM/.test(e.message) && !e.message.includes("re_secret"));
  assert.throws(() => smtpConfig({ SMTP_PASSWORD: "p", EMAIL_FROM: "x@y.z", SMTP_PORT: "abc" }), /SMTP_PORT/);
});

test("otpEmail: subject by kind, code in both bodies", () => {
  assert.match(otpEmail("GitFacet", "sign-in", "123456", 10).subject, /sign-in code/);
  assert.match(otpEmail("GitFacet", "forget-password", "123456", 10).subject, /Reset/);
  const m = otpEmail("GitFacet", "email-verification", "654321", 10);
  assert.match(m.subject, /Verify/);
  assert.ok(m.text.includes("654321") && m.html.includes("654321"));
  assert.match(m.text, /10 minutes/);
});

test("invitationEmail: link present, user-controlled names escaped in HTML", () => {
  const m = invitationEmail("GitFacet", {
    link: "https://gitfacet.com/accept-invitation/inv_1",
    inviter: "Eve <script>",
    organization: `Acme "&" Co`,
    role: "member",
    expiresDays: 7,
  });
  assert.ok(m.text.includes("https://gitfacet.com/accept-invitation/inv_1"));
  assert.ok(m.html.includes('href="https://gitfacet.com/accept-invitation/inv_1"'));
  assert.ok(!m.html.includes("<script>"));
  assert.ok(m.html.includes("Eve &lt;script&gt;") && m.html.includes("Acme &quot;&amp;&quot; Co"));
});

test("enrollmentEmail: link present, inviter name escaped in HTML", () => {
  const m = enrollmentEmail("GitFacet", { link: "https://gitfacet.com/enroll/abc", inviter: "<b>Ops</b>", expiresDays: 14 });
  assert.match(m.text, /https:\/\/gitfacet\.com\/enroll\/abc/);
  assert.match(m.html, /href="https:\/\/gitfacet\.com\/enroll\/abc"/);
  assert.ok(!m.html.includes("<b>Ops</b>"));
  assert.match(m.text, /14 days/);
});
