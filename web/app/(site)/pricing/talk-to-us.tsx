"use client";

import { useActionState, useEffect, useId, useRef, useState } from "react";
import { CONTACT_MESSAGE_MAX } from "@/lib/contact";
import { requestBusinessContact, type FormState } from "@/lib/public-form-client";

/** "Talk to us" button for the Business plan: opens a dialog asking for an email and why they are interested. */
export function TalkToUs({ className = "gf-button gf-button-primary" }: { className?: string }) {
  const dialog = useRef<HTMLDialogElement>(null);
  // A new key after each close gives a fresh form (and a fresh action state) on the next open.
  const [round, setRound] = useState(0);
  // One id per instance: the page renders several dialogs, and each must name itself.
  const titleId = useId();
  return (
    <>
      <button type="button" className={className} onClick={() => dialog.current?.showModal()}>
        Talk to us
      </button>
      <dialog
        ref={dialog}
        className="gf-dialog"
        aria-labelledby={titleId}
        onClose={() => setRound((r) => r + 1)}
        onClick={(e) => {
          if (e.target === e.currentTarget) e.currentTarget.close();
        }}
      >
        <ContactForm key={round} titleId={titleId} onDone={() => dialog.current?.close()} />
      </dialog>
    </>
  );
}

function ContactForm({ titleId, onDone }: { titleId: string; onDone: () => void }) {
  const [state, action, pending] = useActionState<FormState, FormData>(requestBusinessContact, { status: "idle" });
  const id = useId();
  const done = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (state.status === "sent") done.current?.focus();
  }, [state.status]);

  if (state.status === "sent") {
    return (
      <div className="gf-dialog-body" role="status">
        <p className="gf-label">Business plan</p>
        <h2 id={titleId}>Thanks, we got it.</h2>
        <p className="gf-dialog-lead">We will reply by email in under 24 hours to schedule a call.</p>
        <div className="gf-dialog-actions">
          <button ref={done} type="button" className="gf-button gf-button-primary" onClick={onDone}>
            Close
          </button>
        </div>
      </div>
    );
  }

  const error = state.status === "error" ? state : null;
  return (
    <form className="gf-dialog-body" action={action} noValidate>
      <p className="gf-label">Business plan</p>
      <h2 id={titleId}>Talk to us</h2>
      <p className="gf-dialog-lead">We will be back to you in under 24 hours to schedule a call.</p>

      <label className="gf-field" htmlFor={`${id}-email`}>
        <span>Work email</span>
        <input
          id={`${id}-email`}
          name="email"
          type="email"
          autoComplete="email"
          defaultValue={error?.values.email}
          required
          autoFocus
          aria-invalid={error?.field === "email" || undefined}
          aria-describedby={error?.field === "email" ? `${id}-error` : undefined}
        />
      </label>
      <label className="gf-field" htmlFor={`${id}-message`}>
        <span>Tell us why you are interested in GitFacet</span>
        <textarea
          id={`${id}-message`}
          name="message"
          rows={5}
          defaultValue={error?.values.message}
          required
          maxLength={CONTACT_MESSAGE_MAX}
          placeholder="Team size, what you want to share with people and agents, how you handle access today…"
          aria-invalid={error?.field === "message" || undefined}
          aria-describedby={error?.field === "message" ? `${id}-error` : undefined}
        />
      </label>
      {/* Honeypot: hidden from people and assistive tech, filled in by naive bots. */}
      <input className="gf-honeypot" name="website" tabIndex={-1} autoComplete="off" aria-hidden />

      {error && (
        <p id={`${id}-error`} className="gf-field-error" role="alert">
          {error.error}
        </p>
      )}
      <div className="gf-dialog-actions">
        <button type="button" className="gf-button" onClick={onDone}>
          Cancel
        </button>
        <button type="submit" className="gf-button gf-button-primary" disabled={pending}>
          {pending ? "Sending…" : "Send"}
        </button>
      </div>
    </form>
  );
}
