// Erreurs partagées entre la logique (lib/) et les routes.

/** Refus à transformer en 403 `forbidden` (installation disparue, dépôt hors installation, suspendue). */
export class ForbiddenError extends Error {
  constructor(message = "forbidden") {
    super(message);
    this.name = "ForbiddenError";
  }
}

/** Dépendance injoignable ou mal configurée : 503 `unavailable`. */
export class UnavailableError extends Error {
  constructor(message = "unavailable") {
    super(message);
    this.name = "UnavailableError";
  }
}
