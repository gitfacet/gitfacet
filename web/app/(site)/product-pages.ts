/** A page listed in a header menu and in the footer. */
export type NavPage = { href: string; title: string; text: string };

/** Pages listed under "Product" in the header menu and the footer: what GitFacet does. */
export const PRODUCT_PAGES: readonly NavPage[] = [
  {
    href: "/product/knowledge-base",
    title: "Knowledge base",
    text: "One repository for the whole company, public pages and confidential ones.",
  },
  {
    href: "/product/memory",
    title: "Memory",
    text: "Agents write what they learn back to Git, scoped and reviewable.",
  },
  {
    href: "/product/permissions",
    title: "Permissions",
    text: "Read, write and admin per folder, in .permissions files under review.",
  },
  {
    href: "/product/security",
    title: "Security",
    text: "SOC 2-ready knowledge management: access you can review as a diff.",
  },
];

/**
 * Pages listed under "Solutions": who GitFacet is for. They stay under /product/ so existing links
 * keep working and no new public route or reserved workspace name is needed.
 */
export const SOLUTION_PAGES: readonly NavPage[] = [
  {
    href: "/product/agents",
    title: "For Agents",
    text: "Each agent clones only the context its job needs, and writes back its memory.",
  },
  {
    href: "/product/teams",
    title: "For Teams",
    text: "A folder per team, a personal space per person, one repository.",
  },
  {
    href: "/product/developers",
    title: "For Developers",
    text: "A Git server with permissions per folder: clone, pull and push with plain git.",
  },
];
