import "server-only";
import type { CiRun } from "../ci-dispatch";
import { claimIdToken, jobOidcIssuer } from "../ci-job-oidc";
import { appUrl } from "./auth";

export const ciJobIssuer = () => jobOidcIssuer(appUrl());
export const mintIdToken = (run: CiRun, now: Date) => claimIdToken(run, { issuer: ciJobIssuer(), now });
