// Errors shared between business logic (lib/) and routes.

/** Denial mapped to 403 `forbidden` (missing installation, repo outside installation, suspended). */
export class ForbiddenError extends Error {
  constructor(message = "forbidden") {
    super(message);
    this.name = "ForbiddenError";
  }
}

/** Unreachable or misconfigured dependency: 503 `unavailable`. */
export class UnavailableError extends Error {
  constructor(message = "unavailable") {
    super(message);
    this.name = "UnavailableError";
  }
}
