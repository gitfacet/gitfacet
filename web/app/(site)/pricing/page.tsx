import type { Metadata } from "next";
import { headers } from "next/headers";
import { PLUS_PRICE, currencyFor, formatPrice, type Currency } from "@/lib/pricing";
import { ClosingCta, PageHero } from "../site-chrome";
import { PlanCards } from "./plans";
import { TalkToUs } from "./talk-to-us";

export const metadata: Metadata = {
  title: "Pricing — GitFacet",
  description:
    "Free for small teams, Plus for growing ones, Business for companies that need SSO and support. Access control is the same on every plan.",
};

type Plan = "free" | "plus" | "business";
type Cell = string | boolean | "talk";
type Row = { label: React.ReactNode; cells: Record<Plan, Cell> };
type Group = { title: string; rows: Row[] };

/** The comparison table, in the visitor's currency. */
const groups = (currency: Currency): Group[] => [
  {
    title: "Price",
    rows: [
      { label: "Monthly billing", cells: { free: formatPrice(0, currency), plus: `${formatPrice(PLUS_PRICE[currency].monthly, currency)}/seat`, business: "talk" } },
      { label: "Yearly billing", cells: { free: formatPrice(0, currency), plus: `${formatPrice(PLUS_PRICE[currency].yearly, currency)}/seat`, business: "talk" } },
      { label: "Minimum seats", cells: { free: "None", plus: "None", business: "None" } },
    ],
  },
  {
    title: "Usage",
    rows: [
      { label: "People (max)", cells: { free: "3", plus: "50", business: "Unlimited" } },
      { label: "Seats billed", cells: { free: "Free", plus: "Per active seat", business: "Per active seat" } },
      {
        label: "Agent identities",
        cells: { free: "1", plus: `5, then ${formatPrice(PLUS_PRICE[currency].yearly, currency)}/month each`, business: "Unlimited" },
      },
      { label: "Repositories", cells: { free: "1", plus: "3", business: "Unlimited" } },
      { label: "Repo size", cells: { free: "1 GiB", plus: "No plan limit", business: "No plan limit" } },
    ],
  },
  {
    title: "Access control (same on every plan)",
    rows: [
      {
        label: (
          <>
            Per-folder permissions (<code>.permissions</code>)
          </>
        ),
        cells: { free: true, plus: true, business: true },
      },
      { label: "Groups", cells: { free: true, plus: true, business: true } },
      { label: "History cut to each person’s rights", cells: { free: true, plus: true, business: true } },
    ],
  },
  {
    title: "AI assistants",
    rows: [{ label: "MCP connector for Claude, ChatGPT, Cursor and any MCP client", cells: { free: true, plus: true, business: true } }],
  },
  {
    title: "Identity & security",
    rows: [
      { label: "Sign in with Google", cells: { free: true, plus: true, business: true } },
      { label: "Sign in with email", cells: { free: true, plus: true, business: true } },
      { label: "SAML SSO", cells: { free: false, plus: false, business: true } },
      { label: "Enforce SSO only", cells: { free: false, plus: false, business: true } },
      { label: "Max token lifetime policy", cells: { free: false, plus: false, business: true } },
      { label: "Revoke all sessions for one person", cells: { free: false, plus: false, business: true } },
    ],
  },
  {
    title: "Support & paperwork",
    rows: [
      { label: "Support", cells: { free: "Community", plus: "Agent + email (2 business days)", business: "Shared channel" } },
      { label: "Onboarding call", cells: { free: false, plus: false, business: true } },
      { label: "Invoices, DPA, security questionnaire", cells: { free: false, plus: false, business: true } },
    ],
  },
];

const PLAN_IDS: Plan[] = ["free", "plus", "business"];

function Mark({ value }: { value: Cell }) {
  if (value === "talk") return <TalkToUs className="gf-link-button" />;
  if (value === true) {
    return (
      <span className="gf-yes">
        <svg viewBox="0 0 16 16" aria-hidden focusable="false">
          <path d="M3.5 8.5l3 3 6-7" />
        </svg>
        <span className="sr-only">Included</span>
      </span>
    );
  }
  if (value === false) {
    return (
      <span className="gf-no">
        <span aria-hidden>—</span>
        <span className="sr-only">Not included</span>
      </span>
    );
  }
  return <>{value}</>;
}

/**
 * /pricing: the three plans, then every feature side by side. Paid plans are billed per active seat, in euros
 * for visitors in a euro country (Cloudflare's CF-IPCountry, else the browser language's region)
 * and in dollars for everyone else.
 */
export default async function PricingPage() {
  const h = await headers();
  const currency = currencyFor({ country: h.get("cf-ipcountry"), acceptLanguage: h.get("accept-language") });
  return (
    <>
      <PageHero
        compact
        label="Pricing"
        title="Same permissions on every plan."
        lead="Folder-level access and filtered history come with every workspace, free included. Paid plans are billed per active seat."
      />

      <section className="gf-section gf-section-plans" aria-label="Plans">
        <div className="gf-container">
          <PlanCards currency={currency} />
        </div>
      </section>

      <section className="gf-section" aria-labelledby="compare-plans-title">
        <div className="gf-container">
          <div className="gf-section-head">
            <div>
              <p className="gf-label">Compare plans</p>
              <h2 id="compare-plans-title">Everything in each plan.</h2>
            </div>
            <p className="gf-lead">
              Give every pipeline and assistant its own agent identity: each plan includes some, and Business has no limit.
            </p>
          </div>
          <div className="gf-table-scroll">
            <table className="gf-table gf-pricing">
              <colgroup>
                <col className="gf-pricing-label" />
                <col />
                <col />
                <col />
              </colgroup>
              <thead>
                <tr>
                  <th scope="col">Feature</th>
                  <th scope="col">Free</th>
                  <th scope="col" data-us>
                    Plus
                  </th>
                  <th scope="col">Business</th>
                </tr>
              </thead>
              {groups(currency).map((g) => (
                <tbody key={g.title}>
                  <tr className="gf-pricing-group">
                    <th scope="colgroup" colSpan={4}>
                      <span>{g.title}</span>
                    </th>
                  </tr>
                  {g.rows.map((r, i) => (
                    <tr key={i}>
                      <th scope="row">{r.label}</th>
                      {PLAN_IDS.map((plan) => (
                        <td key={plan} data-us={plan === "plus" || undefined}>
                          <Mark value={r.cells[plan]} />
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              ))}
            </table>
          </div>
        </div>
      </section>

      <ClosingCta
        title="Start with three people and an agent."
        text="Create your account now. Once we approve it, create your workspace and write your first .permissions file in minutes."
      />
    </>
  );
}
