export const SECRET_NAME = /^[A-Z][A-Z0-9_]{0,63}$/;
export const SECRET_QUOTA = 100;

export function validSecretName(name: unknown): name is string {
  return typeof name === "string" && SECRET_NAME.test(name) && !name.startsWith("GITHUB_") && !name.startsWith("GITFACET_");
}
