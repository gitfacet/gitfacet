#!/usr/bin/env bash
# assert-clerk-config.sh <staging|production|stress>
# Fails unless the sign-in settings a cd-saas job is about to use belong together. Used by
# cd-saas.yml before a web image is built or anything is applied for an environment, and by
# stress.yml before anything is applied (stress has no default issuer: an empty OIDC_ISSUER means
# the GitHub environment "stress" was never filled by clerk-instance.sh, and the repository-level
# Clerk keys, another application's, would be used).
#
# A job that declares a GitHub environment silently falls back to the repository-level secret or
# variable when the environment has none. The repository-level Clerk keys may be those of another
# instance (a development one): a production run would then bake them into the front, and
# infra/envs/prod would change that instance's settings. And when the front's key and the
# gateway's OIDC_ISSUER name different Clerk instances, nobody can sign in.
#
# Reads (environment variables, as the workflow passes them):
#   NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY  pk_live_|pk_test_ + base64("<front-end host>$"); public.
#   CLERK_SECRET_KEY                   sk_live_|sk_test_…; only its prefix is ever looked at.
#   OIDC_ISSUER                        empty: the environment's default, as in cd-saas.yml and
#                                      infra/envs/<env>/variables.tf.
#   production only: CLERK_DNS_RECORDS and GH_APP_ID, GH_APP_SLUG, GH_APP_PRIVATE_KEY,
#   GH_APP_WEBHOOK_SECRET, GH_APP_CLIENT_ID, GH_APP_CLIENT_SECRET (the production job reads them
#   and none has a repository-level value that would be right for production).
#   CLERK_GITHUB_ENVIRONMENT  GitHub environment the values came from, named in the failure
#                             message (default: <staging|production>; infra-ci's plan sets
#                             staging-plan).
#   CLERK_BACKEND_API_URL     must be unset or https://api.clerk.com; a loopback mock
#                             (http://127.0.0.1:<port>, http://localhost:<port>) only with
#                             CLERK_INSTANCE_TEST_MOCK=1, as in the dry run.
# Checks:
#   1. the publishable key is well formed and its decoded host equals the host of the issuer;
#   2. the secret key is of the same kind (live or test) as the publishable key;
#   3. production only: both keys are live keys, and the values above are present;
#   4. once 1-3 pass, the secret key belongs to the issuer's instance: Clerk's Backend API
#      (GET /v1/domains with the secret key) must name the issuer as the frontend_api_url of the
#      instance's primary domain. Any other answer, or no answer, fails (an sk_live_ key of another
#      instance would otherwise let OpenTofu's Clerk provider change that other instance).
# Never prints a secret value. Exit 0 when consistent, 1 otherwise (every problem listed), 64 on
# bad usage.
# Tracing off: under `bash -x`, the line writing the secret key's header would print it.
{ set +x; } 2>/dev/null
set -euo pipefail
case ${1:-} in
  staging) default_issuer=https://clerk.staging.gitfacet.com ;;
  production) default_issuer=https://clerk.gitfacet.com ;;
  stress) default_issuer='' ;;
  *)
    echo "usage: assert-clerk-config.sh <staging|production|stress>" >&2
    exit 64
    ;;
esac
env_name=$1
gh_env=${CLERK_GITHUB_ENVIRONMENT:-$env_name}
pk=${NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY:-}
issuer=${OIDC_ISSUER:-$default_issuer}
problems=()
problem() { problems+=("$1"); }

# 1. Publishable key → front-end host; issuer → host; they must be equal.
pk_kind='' pk_host=''
if [[ $pk =~ ^pk_(live|test)_([A-Za-z0-9+/_-]+=*)$ ]]; then
  pk_kind=${BASH_REMATCH[1]}
  b64=${BASH_REMATCH[2]%%=*}
  b64=${b64//-/+} b64=${b64//_//}
  while ((${#b64} % 4)); do b64+='='; done
  decoded=$(printf '%s' "$b64" | base64 -d 2>/dev/null | tr -d '\0') || decoded=''
  if [[ $decoded =~ ^([a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+)\$$ ]]; then
    pk_host=${BASH_REMATCH[1]}
  else
    problem "NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY ($pk) does not decode to \"<host>\$\": expected pk_live_ or pk_test_ followed by the base64 of the Clerk front-end host and a \$."
  fi
elif [[ -z $pk ]]; then
  problem "NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY is empty: expected the publishable key of the $env_name Clerk instance."
else
  problem "NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY ($pk) is malformed: expected pk_live_ or pk_test_ followed by base64."
fi

issuer_host=''
if [[ $issuer =~ ^https://([a-z0-9.-]+)/?$ ]]; then
  issuer_host=${BASH_REMATCH[1]}
else
  problem "OIDC_ISSUER ($issuer) is not of the form https://<host>: it must be the Clerk front-end URL of the $env_name instance."
fi
if [[ -n $pk_host && -n $issuer_host && $pk_host != "$issuer_host" ]]; then
  problem "NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY names the Clerk instance $pk_host but OIDC_ISSUER is https://$issuer_host: the publishable key's host must equal the issuer's host, otherwise the front and the gateway trust different sign-in providers (a secret or variable missing from the $env_name environment falls back to the repository-level value)."
fi

# 2. Secret key: same kind as the publishable key. Only the prefix is read, never printed beyond it.
sk_kind=''
case ${CLERK_SECRET_KEY:-} in
  '') problem "CLERK_SECRET_KEY is empty: expected the secret key of the $env_name Clerk instance." ;;
  sk_live_?*) sk_kind='live' ;;
  sk_test_?*) sk_kind='test' ;;
  *) problem "CLERK_SECRET_KEY is malformed (value not shown): expected sk_live_… or sk_test_…." ;;
esac
if [[ -n $pk_kind && -n $sk_kind && $pk_kind != "$sk_kind" ]]; then
  problem "CLERK_SECRET_KEY is a $sk_kind key but NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY is a $pk_kind key: both keys must come from the same Clerk instance (sk_live_ with pk_live_, sk_test_ with pk_test_)."
fi

# 3. Production: live keys only, and no value that would silently come from elsewhere.
if [[ $env_name == production ]]; then
  if [[ -n $pk_kind && $pk_kind != live ]]; then
    problem "NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY is a test key ($pk): production needs the pk_live_ key of the production Clerk instance, set in the GitHub environment \"production\"."
  fi
  if [[ -n $sk_kind && $sk_kind != live ]]; then
    problem "CLERK_SECRET_KEY is a test key (value not shown): production needs the sk_live_ key of the production Clerk instance, set in the GitHub environment \"production\"."
  fi
  for name in CLERK_DNS_RECORDS GH_APP_ID GH_APP_SLUG GH_APP_PRIVATE_KEY GH_APP_WEBHOOK_SECRET GH_APP_CLIENT_ID GH_APP_CLIENT_SECRET; do
    if [[ -z ${!name:-} || ${!name} =~ ^[[:space:]]+$ ]]; then
      problem "$name is empty: production needs it in the GitHub environment \"production\"."
    fi
  done
fi

# 4. The secret key belongs to the issuer's instance (only asked once the values look consistent).
if ((${#problems[@]} == 0)); then
  api=${CLERK_BACKEND_API_URL:-https://api.clerk.com}
  api=${api%/}
  if [[ $api != https://api.clerk.com ]] &&
    ! [[ ${CLERK_INSTANCE_TEST_MOCK:-} == 1 && $api =~ ^http://(127\.0\.0\.1|localhost):[0-9]{1,5}$ ]]; then
    problem "CLERK_BACKEND_API_URL is set to '$api': only https://api.clerk.com is accepted (the secret key is sent there). Unset it."
  else
    tmp=$(mktemp -d)
    chmod 700 "$tmp"
    trap 'rm -rf "$tmp"' EXIT
    (
      umask 077
      printf 'Authorization: Bearer %s\n' "$CLERK_SECRET_KEY" >"$tmp/auth"
    )
    # Transient answers only (timeout, 408, 429, 5xx) are retried, by curl; a 401 or 403 is final.
    code=$(curl -sS --max-time 20 --retry 3 --retry-max-time 60 --proto '=https,http' -o "$tmp/body" \
      -w '%{http_code}' -H @"$tmp/auth" -H 'Accept: application/json' "$api/v1/domains" 2>/dev/null) || code=000
    if [[ $code != 200 ]]; then
      problem "Clerk's Backend API did not accept CLERK_SECRET_KEY (GET $api/v1/domains: HTTP $code; value not shown), so it cannot be shown to belong to https://$issuer_host. Expected the secret key of that instance."
    elif ! jq -e '(.data | type == "array") and all(.data[]; (.is_satellite | type) == "boolean")' "$tmp/body" >/dev/null 2>&1; then
      # Fail closed: a satellite written as "true" (or missing) must not count as the primary domain.
      problem "Clerk's Backend API answer (GET $api/v1/domains) has no domain list with a boolean is_satellite, so CLERK_SECRET_KEY cannot be shown to belong to https://$issuer_host."
    else
      fapi=$(jq -r '[.data[] | select(.is_satellite == false) | .frontend_api_url // empty | sub("/+$"; "")] | unique | join(" ")' "$tmp/body" 2>/dev/null) || fapi=''
      if [[ $fapi != "https://$issuer_host" ]]; then
        problem "CLERK_SECRET_KEY (value not shown) belongs to the Clerk instance '${fapi:-<no primary domain in the answer>}', but OIDC_ISSUER is https://$issuer_host: the secret key of another instance would let OpenTofu's Clerk provider change that instance."
      fi
    fi
  fi
fi

if ((${#problems[@]} > 0)); then
  problem "Fix: bash infra/bootstrap/clerk-instance.sh check $env_name shows what differs, and apply $env_name publishes the right values to the GitHub environment \"$gh_env\" (with --rewrite-secrets for keys that are present but wrong)."
  for p in "${problems[@]}"; do
    if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::error title=Clerk settings do not belong together::$p"; else echo "assert-clerk-config: $p" >&2; fi
  done
  exit 1
fi
echo "assert-clerk-config: $env_name uses the $pk_kind Clerk instance $pk_host (issuer https://$issuer_host)"
