// Plan prices and the currency shown to a visitor. Pure: the pricing page passes in the request's
// country (Cloudflare CF-IPCountry) and Accept-Language.

export type Currency = "EUR" | "USD";
export type Billing = "monthly" | "yearly";

/** Plus, per seat per month, by currency and billing period. Yearly is 20% off monthly. */
export const PLUS_PRICE: Record<Currency, Record<Billing, number>> = {
  EUR: { monthly: 6.25, yearly: 5 },
  USD: { monthly: 7.5, yearly: 6 },
};

/**
 * Countries and territories where the euro is the currency: the 21 euro-area members (Bulgaria
 * joined on 1 January 2026) and the places that use it by agreement or unilaterally.
 */
export const EURO_COUNTRIES: ReadonlySet<string> = new Set([
  "AT", "BE", "BG", "HR", "CY", "EE", "FI", "FR", "DE", "GR", "IE", "IT", "LV", "LT", "LU", "MT", "NL", "PT", "SK", "SI", "ES",
  "AD", "MC", "SM", "VA", "ME", "XK",
  // French overseas departments and other euro territories with their own ISO codes.
  "GP", "MQ", "GF", "RE", "YT", "PM", "BL", "MF", "AX",
]);

/** Country from the first Accept-Language entry with a region ("fr-FR" → "FR"), or null. */
export function countryFromAcceptLanguage(header: string | null | undefined): string | null {
  for (const part of (header ?? "").split(",")) {
    const m = /^\s*[a-zA-Z]{2,3}[-_]([a-zA-Z]{2})\b/.exec(part);
    if (m) return m[1].toUpperCase();
  }
  return null;
}

/**
 * Euros for a visitor in a country that uses the euro, dollars for everyone else. The IP country
 * wins; without it (local development, header missing), the region of the browser language.
 * Cloudflare sends "XX" (unknown) and "T1" (Tor): no country.
 */
export function currencyFor(c: { country?: string | null; acceptLanguage?: string | null }): Currency {
  const ip = c.country?.trim().toUpperCase();
  const country = ip && ip !== "XX" && ip !== "T1" ? ip : countryFromAcceptLanguage(c.acceptLanguage);
  return country && EURO_COUNTRIES.has(country) ? "EUR" : "USD";
}

/** "€5", "€6.25", "$7.50", "$0": cents only when there are some. */
export function formatPrice(amount: number, currency: Currency): string {
  const cents = !Number.isInteger(amount);
  return new Intl.NumberFormat("en-US", { style: "currency", currency, minimumFractionDigits: cents ? 2 : 0, maximumFractionDigits: 2 }).format(amount);
}

/** Yearly discount, in whole percent (20 for Plus). */
export function yearlyDiscount(currency: Currency): number {
  const p = PLUS_PRICE[currency];
  return Math.round((1 - p.yearly / p.monthly) * 100);
}
