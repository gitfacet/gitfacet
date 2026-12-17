"use client";

import { useState } from "react";
import Link from "next/link";
import { PLUS_PRICE, formatPrice, yearlyDiscount, type Billing, type Currency } from "@/lib/pricing";
import { TalkToUs } from "./talk-to-us";

type Plan = "free" | "plus" | "business";

/** A plan line; `extraIdentity` adds a muted note with the price of each identity past the quota. */
type Point = string | { text: string; extraIdentity: true };

const PLANS: { id: Plan; name: string; blurb: string; points: Point[] }[] = [
  {
    id: "free",
    name: "Free",
    blurb: "For a small team trying GitFacet on one repository.",
    points: ["Up to 3 people", "1 agent identity", "1 repository, 1 GiB"],
  },
  {
    id: "plus",
    name: "Plus",
    blurb: "For a growing team sharing a few repositories with people and agents.",
    points: ["Up to 50 people", { text: "5 agent identities", extraIdentity: true }, "3 repositories"],
  },
  {
    id: "business",
    name: "Business",
    blurb: "For companies that need SSO, security policies and a direct line to the team.",
    points: ["Unlimited people and identities", "Unlimited repositories", "SAML SSO, enforced", "Shared support channel"],
  },
];

function Price({ plan, currency, billing }: { plan: Plan; currency: Currency; billing: Billing }) {
  if (plan === "free") return <b>{formatPrice(0, currency)}</b>;
  if (plan === "business") return <b>Talk to us</b>;
  const p = PLUS_PRICE[currency];
  return billing === "yearly" ? (
    <>
      <b>{formatPrice(p.yearly, currency)}</b> per seat / month, billed yearly
      <br />
      <span>{formatPrice(p.monthly, currency)} billed monthly</span>
    </>
  ) : (
    <>
      <b>{formatPrice(p.monthly, currency)}</b> per seat / month, billed monthly
      <br />
      <span>
        {formatPrice(p.yearly, currency)} billed yearly, save {yearlyDiscount(currency)}%
      </span>
    </>
  );
}

/** The three plan cards, with a monthly / yearly switch (yearly by default). */
export function PlanCards({ currency }: { currency: Currency }) {
  const [billing, setBilling] = useState<Billing>("yearly");
  const discount = yearlyDiscount(currency);
  return (
    <>
      {/* Two toggle buttons (aria-pressed): plain buttons, so Tab and Enter/Space work as they are. */}
      <div className="gf-billing" role="group" aria-label="Billing period">
        {(["monthly", "yearly"] as const).map((b) => (
          <button key={b} type="button" aria-pressed={billing === b} onClick={() => setBilling(b)}>
            {b === "monthly" ? "Monthly" : "Yearly"}
            {b === "yearly" && <span className="gf-billing-save">Save {discount}%</span>}
          </button>
        ))}
      </div>
      <ul className="gf-plans">
        {PLANS.map((p) => (
          <li key={p.id} data-featured={p.id === "plus" || undefined}>
            <p className="gf-label">{p.name}</p>
            <p className="gf-plan-price" aria-live={p.id === "plus" ? "polite" : undefined}>
              <Price plan={p.id} currency={currency} billing={billing} />
            </p>
            <p className="gf-plan-blurb">{p.blurb}</p>
            <ul className="gf-checklist">
              {p.points.map((pt) =>
                typeof pt === "string" ? (
                  <li key={pt}>{pt}</li>
                ) : (
                  // An extra identity costs one Plus seat at the yearly rate, whatever the billing toggle.
                  <li key={pt.text}>
                    <span>
                      {pt.text}{" "}
                      <span className="gf-plan-note">+{formatPrice(PLUS_PRICE[currency].yearly, currency)}/month per additional identity</span>
                    </span>
                  </li>
                ),
              )}
            </ul>
            <div className="gf-plan-cta">
              {p.id === "business" ? (
                <TalkToUs />
              ) : (
                <Link className={`gf-button${p.id === "plus" ? " gf-button-primary" : ""}`} href="/request-access">
                  Create your workspace
                </Link>
              )}
            </div>
          </li>
        ))}
      </ul>
    </>
  );
}
