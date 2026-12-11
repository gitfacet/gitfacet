# GitFacet AI pull-request reviewer

An advisory reviewer comments on every pull request. A DeepSeek model, called through OpenRouter,
explores the pull request with read-only tools and publishes one GitHub review. It never approves,
never requests changes and never turns a pull request red for a reason of its own.

Files:

| File | Role |
|---|---|
| [`.github/workflows/ai-review.yml`](../.github/workflows/ai-review.yml) | The only workflow: gate, checkouts, stage, review, publish |
| [`scripts/ai-review/review.py`](../scripts/ai-review/review.py) | Standard-library Python: diff staging, agent loop, OpenRouter client, GitHub publication |
| [`scripts/ai-review/review-agent.md`](../scripts/ai-review/review-agent.md) | Versioned system prompt with GitFacet's review priorities |
| [`scripts/ai-review/tests/`](../scripts/ai-review/tests/) | Unit tests against fake OpenRouter and GitHub servers |

## How it works

1. **Gate.** The job reads the pull request from the GitHub API and stops, green with a warning,
   for a draft, a bot author (Dependabot), a fork, a closed pull request, a head that has already
   moved, or a missing `OPENROUTER_API_KEY` secret.
2. **Trusted code.** The reviewer script and its prompt are checked out from a trusted revision:
   the pull request's base commit for a `pull_request` event, the workflow commit for a manual
   run. Never from the pull-request head. If that revision has no compatible reviewer
   (`REVIEW_INTERFACE_VERSION = 2` in `review.py`), the job is skipped with a warning. This is what
   happens on the pull request that introduces or changes the interface: the new reviewer runs
   once it is on the base branch.
3. **Pull request as data.** The head is checked out in a separate folder without credentials,
   submodules or LFS. Nothing in it is executed. The diff is computed against the merge base with
   Git attributes read from the merge base, so a pull request cannot hide its own content with
   `-diff` in `.gitattributes`.
4. **Agent loop.** The model receives the description, the changed-file list and the diff (or only
   the list when the diff is over 120,000 characters). Its tools are `list_files`, `read_file`
   (line ranges), `search` (pure Python, literal or regex), `get_file_diff` and `submit_review`.
   No write, execution or network tool exists. Paths stay inside the checkout: `..`, absolute
   paths, `.git/` and symbolic links are refused, binary and very large files are skipped.
5. **Validation with feedback.** An invalid `submit_review` (format, or an anchor that is not a
   commentable line of the diff) goes back to the model with the error and the valid line ranges
   of the file. After two corrections, findings still without a valid anchor are listed in the
   review body instead of failing the review.
6. **Publication.** A separate step re-checks that the head has not moved, skips if a review
   already carries the marker `gitfacet-ai-review:<head sha>`, posts one `COMMENT` review, and
   hides the reviewer's older reviews as outdated (GraphQL `minimizeComment`). `@mentions` are
   neutralized, HTML comments and forged markers removed, bodies kept under GitHub's 65,536
   character limit. If GitHub refuses an inline anchor, the findings move into the body.

The step that holds the OpenRouter key has no GitHub token; the steps that hold the GitHub token
never see the key. `tests/ci/verify-dist-and-workflows.sh` checks this, along with the triggers
and the trusted script path.

## Setting the secret

The key is a **repository** secret, not an environment secret. An environment protects a secret
only through its rules (required reviewers, branch policy), and neither fits: the job must run on
every pull-request branch without a manual approval. An environment without rules adds nothing and
writes a "deployed" event into every pull request's timeline. ADR-010's rule against
repository-level secrets concerns publishing credentials, which this key is not.

From a workstation authenticated to GitHub (the command prompts for the value):

```sh
gh secret set OPENROUTER_API_KEY --repo gitfacet/gitfacet
```

The `ai-review` environment created for the previous version is no longer used and can be deleted.

## Variables

Repository variables (Settings, Secrets and variables, Actions, Variables), all optional:

| Variable | Default | Purpose |
|---|---|---|
| `GITFACET_REVIEW_MODEL` | `deepseek/deepseek-v4-pro-0813` | OpenRouter model. Cheaper fallback: `deepseek/deepseek-v4.1-flash-1017` |
| `GITFACET_REVIEW_RUNNER` | `ubuntu-latest` | Runner label (the runner needs `python3` 3.10+ and `git` 2.40+) |
| `GITFACET_REVIEW_PROVIDERS` | (any eligible) | Comma-separated OpenRouter provider slugs allowed, e.g. `deepinfra,nebius` |

Budgets are environment variables of the review step, with these defaults: 30 model turns
(`GITFACET_REVIEW_MAX_TURNS`), 1,500,000 cumulative input tokens (`..._MAX_INPUT_TOKENS`),
900 seconds (`..._MAX_SECONDS`), 20,000 characters per tool result (`..._MAX_TOOL_CHARS`),
32,000 output tokens per call, reasoning included (`..._MAX_OUTPUT_TOKENS`), 120,000 characters
of inline diff (`..._INLINE_DIFF_CHARS`), reasoning effort `medium`
(`GITFACET_REVIEW_REASONING_EFFORT`). Near a limit the model is told to submit and
`submit_review` becomes mandatory; if it still does not submit, nothing is published and the job
ends green with a warning.

Both models were checked on 2026-12-11 in `https://openrouter.ai/api/v1/models`: 1M-token
context, tool calls supported, and several zero-data-retention endpoints each.

## Data sent to OpenRouter

Every request carries `provider: {data_collection: "deny", zdr: true, require_parameters: true}`:
OpenRouter routes only to endpoints that neither store nor train on the data, and that support
every parameter of the request (tools, reasoning). If no endpoint qualifies, the job ends green
with a warning naming this policy. Error handling: 429 and 5xx are retried with growing waits,
honouring `Retry-After`; a refused key (401), exhausted credits (402) or a refusal (403) stop the
review with a clear warning.

## Manual run

Actions, `ai-review`, "Run workflow", enter the pull-request number. It also reviews drafts. The
reviewer code then comes from the branch the workflow is run from (normally `main`).

```sh
gh workflow run ai-review.yml --repo gitfacet/gitfacet -f pull_request=123
```

## Expected cost

The job summary shows the turns, tool calls, tokens and the cost reported by OpenRouter for each
review. Order of magnitude, to be confirmed on the first real reviews:

- **Model.** With `deepseek-v4-pro-0813` on zero-data-retention endpoints (about $1.0 to $1.3 per
  million input tokens and $2 to $4 per million output tokens on 2026-12-11), a typical review of
  10 to 20 turns costs about $0.20 to $0.80. The input-token budget caps a review at about $2.
  `deepseek-v4.1-flash-1017` costs roughly ten times less.
- **Runner.** 3 to 15 minutes on a GitHub-hosted runner: $0.02 to $0.09.

## Threat model

- Anyone who can push a branch to this repository can change `ai-review.yml` in a pull request,
  and the workflow file of a `pull_request` run comes from the pull request. Such a person can
  therefore read `OPENROUTER_API_KEY`. The trusted checkout protects against injected content in
  ordinary pull requests, not against a collaborator who edits the workflow; `.github/` changes
  require a maintainer review (CODEOWNERS), which comes after the run.
- Forks are disabled on this repository and fork pull requests are skipped: no outside
  contributor reaches the secret.
- Hence: use a **dedicated OpenRouter key with a spending limit**, used for nothing else, and
  rotate it when a collaborator leaves.
- The model reads untrusted text. The prompt says so, its tools cannot write or execute anything,
  and its output is validated and neutralized before publication. A prompt injection can at worst
  produce a misleading advisory comment.

## Runner cost comparison

Checked on 2026-12-11. Price per minute for a Linux x64 runner with 2 vCPU on a private
repository.

| Provider | Price/min | Included | Notes |
|---|---|---|---|
| [GitHub-hosted](https://docs.github.com/en/billing/reference/actions-runner-pricing) | $0.006 | $12 credit/month on the Free plan | Price cut on January 1, 2026; 4-core runners require the Team plan |
| [Ubicloud](https://www.ubicloud.com/docs/about/pricing) | $0.00125 (confirm at sign-up: the pricing page shows several values) | 1,250 min/month | Label `ubicloud-standard-2`, data centers in Germany |
| [Blacksmith](https://www.blacksmith.sh/pricing) | $0.004 | 3,000 min/month | Label `blacksmith-2vcpu-ubuntu-2404`, microVM destroyed after each job, SOC 2 Type 2, EU regions |
| [WarpBuild](https://www.warpbuild.com/pricing) | $0.004 | Not stated | |
| [Namespace](https://namespace.so/pricing) | $0.002 prepaid | $100/month plan | Worth it above about 25,000 min/month |
| [Depot](https://depot.dev/pricing) | $0.006 | $20/month for 2,000 min | Not cheaper than GitHub |
| [RunsOn](https://runs-on.com/pricing) | About $0.0009 + AWS | €300/year license | Runs in your own AWS account |
| [BuildJet](https://buildjet.com/for-github-actions) | Closed | | |
| [Backblaze B2](https://www.backblaze.com/cloud-storage/pricing) | Storage only | | Provides no runners |

GitHub announced on December 16, 2025 a $0.002/min platform fee on third-party and self-hosted
runners, then suspended it the next day; it does not apply as of this writing.

Switching runner needs no code change: set `GITFACET_REVIEW_RUNNER` to the provider's label once
its GitHub app is installed on the organization.
