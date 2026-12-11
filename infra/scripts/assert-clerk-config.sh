#!/usr/bin/env bash
# assert-clerk-config.sh <staging|production>
# Fails unless the sign-in settings a cd-saas job is about to use belong together. Used by
# cd-saas.yml before a web image is built or anything is applied for an environment.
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
# Checks:
#   1. the publishable key is well formed and its decoded host equals the host of the issuer;
#   2. the secret key is of the same kind (live or test) as the publishable key;
#   3. production only: both keys are live keys, and the values above are present.
# Never prints a secret value. Exit 0 when consistent, 1 otherwise (every problem listed), 64 on
# bad usage.
set -euo pipefail
case ${1:-} in
  staging) default_issuer=https://clerk.staging.gitfacet.com ;;
  production) default_issuer=https://clerk.gitfacet.com ;;
  *)
    echo "usage: assert-clerk-config.sh <staging|production>" >&2
    exit 64
    ;;
esac
env_name=$1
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

if ((${#problems[@]} > 0)); then
  for p in "${problems[@]}"; do
    if [[ -n ${GITHUB_ACTIONS:-} ]]; then echo "::error title=Clerk settings do not belong together::$p"; else echo "assert-clerk-config: $p" >&2; fi
  done
  exit 1
fi
echo "assert-clerk-config: $env_name uses the $pk_kind Clerk instance $pk_host (issuer https://$issuer_host)"
