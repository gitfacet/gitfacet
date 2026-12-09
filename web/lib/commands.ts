/** Les deux commandes à copier pour un dépôt exposé (§4.6). L'origine vient de GITACL_PUBLIC_URL. */
export function repoCommands(gateway: string, fullName: string): string[] {
  const url = `${gateway.replace(/\/+$/, "")}/${fullName}.git`;
  return [`gfct auth login --url ${url}`, `git clone ${url}`];
}
