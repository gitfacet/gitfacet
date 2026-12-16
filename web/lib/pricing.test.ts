// Plan prices: euros in euro countries, dollars elsewhere, yearly 20% off.
import { test } from "node:test";
import assert from "node:assert/strict";
import { PLUS_PRICE, countryFromAcceptLanguage, currencyFor, formatPrice, yearlyDiscount } from "./pricing.ts";

test("Plus prices", () => {
  assert.deepEqual(PLUS_PRICE.EUR, { monthly: 6.25, yearly: 5 });
  assert.deepEqual(PLUS_PRICE.USD, { monthly: 7.5, yearly: 6 });
});

test("yearly billing is 20% off in both currencies", () => {
  assert.equal(yearlyDiscount("EUR"), 20);
  assert.equal(yearlyDiscount("USD"), 20);
});

test("euro countries get euros, others dollars", () => {
  for (const c of ["FR", "de", "ES", "IT", "NL", "BG", "HR", "ME", "MC"]) assert.equal(currencyFor({ country: c }), "EUR", c);
  // In the EU but not on the euro: dollars.
  for (const c of ["US", "GB", "CH", "SE", "PL", "DK", "CZ", "HU", "RO", "JP"]) assert.equal(currencyFor({ country: c }), "USD", c);
});

test("the IP country wins over the browser language", () => {
  assert.equal(currencyFor({ country: "US", acceptLanguage: "fr-FR,fr;q=0.9" }), "USD");
  assert.equal(currencyFor({ country: "FR", acceptLanguage: "en-US" }), "EUR");
});

test("without a usable IP country, the browser language's region decides", () => {
  assert.equal(currencyFor({ acceptLanguage: "fr-FR,fr;q=0.9,en;q=0.8" }), "EUR");
  assert.equal(currencyFor({ country: "XX", acceptLanguage: "de-DE" }), "EUR");
  assert.equal(currencyFor({ country: "T1", acceptLanguage: "es-ES" }), "EUR");
  assert.equal(currencyFor({ acceptLanguage: "en-GB" }), "USD");
  // A language alone says nothing about the country: dollars.
  assert.equal(currencyFor({ acceptLanguage: "fr" }), "USD");
  assert.equal(currencyFor({}), "USD");
});

test("Accept-Language parsing", () => {
  assert.equal(countryFromAcceptLanguage("en;q=0.9, pt-PT;q=0.8"), "PT");
  assert.equal(countryFromAcceptLanguage("zh-Hant-TW"), null);
  assert.equal(countryFromAcceptLanguage("es_ES"), "ES");
  assert.equal(countryFromAcceptLanguage(null), null);
});

test("prices are formatted with cents only when needed", () => {
  assert.equal(formatPrice(5, "EUR"), "€5");
  assert.equal(formatPrice(6.25, "EUR"), "€6.25");
  assert.equal(formatPrice(7.5, "USD"), "$7.50");
  assert.equal(formatPrice(6, "USD"), "$6");
  assert.equal(formatPrice(0, "EUR"), "€0");
});
