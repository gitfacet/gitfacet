import "server-only";
import type { CiRun } from "../ci-dispatch";
import { jobOidcIssuer, jobOidcKey, mintJobIdToken } from "../ci-job-oidc";
import { appUrl } from "./auth";

export const ciJobIssuer = () => jobOidcIssuer(appUrl());
export const mintIdToken = (run: CiRun, now: Date) => mintJobIdToken(run, { issuer: ciJobIssuer(), key: jobOidcKey(), now });
