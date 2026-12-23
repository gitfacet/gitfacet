# GitFacet AI pull-request reviewer

Every pull request gets a review from a DeepSeek model, called through OpenRouter in its own isolated
`ai-review` job inside `ci.yml`. The model explores the pull request with read-only tools; the job publishes one summary
comment and one `COMMENT` review per commit. It never approves and never requests changes.

| File | Role |
|---|---|
| [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) | Stages the base reviewer, then runs `start` and `publish` in the `ai-review` job |
| [`scripts/ai-review/review.py`](../scripts/ai-review/review.py) | Standard-library Python: preparation, model loop, OpenRouter client, GitHub publication |
| [`scripts/ai-review/review-agent.md`](../scripts/ai-review/review-agent.md) | Versioned system prompt with GitFacet's review priorities |
| [`scripts/ai-review/tests/`](../scripts/ai-review/tests/) | Unit tests against a scratch repository and fake OpenRouter and GitHub servers, run by `tests/ci/verify-dist-and-workflows.sh` |

The job checks out the pull-request merge commit for the tests, but stages `review.py` and
`review-agent.md` from the pull request's base commit before exposing the key. A pull request
therefore cannot replace the reviewer implementation or prompt with its own files. Changes to the
reviewer take effect after they are merged and are then reviewed by the previous trusted version.

## How it works

1. **Stage and start (right after checkout, never fails).** A shell step extracts the reviewer
   implementation and prompt from the base commit with `git show`, without executing files from
   the pull request. It also stores compressed, base64-encoded copies in runner step outputs before
   any pull-request task runs. The start step decodes those outputs into its short-lived launch
   path immediately before executing the trusted process. The process is fully started before the
   next task step can run. It then reads the `pull_request` event, computes the diff from the merge
   base to the head, and writes the head's files into
   `$RUNNER_TEMP/ai-review/head` straight from Git objects (no checkout, filter or hook; symbolic
   links and submodules skipped). Before the child starts, it also passes an unlinked, read-only
   archive of `state.json`, `pr.diff`, the prompt inputs and the materialized head through an
   inherited file descriptor. The model and its tools read that archive snapshot, never the
   task-writable files after tasks begin. The job's working directory, a merge commit that later
   steps modify, is never read. Git attributes come from the merge base, so a pull request cannot hide
   its content with `-diff` in `.gitattributes`. Repository instructions (`AGENTS.md`,
   `CLAUDE.md`) are read from the merge base too. It then starts the model loop as a background
   process in its own session. If either runner output is malformed, the step records an explicit
   reviewer error and exits successfully so the CI tasks still run. The final publish step reports
   that cause after the tasks finish. Otherwise, the child decodes the runner-captured reviewer source and prompt
   from its environment, so neither the model loop nor its timeout-limited regular-expression
   worker reopens the staged path after tasks begin. The regular-expression worker receives file
   contents from the same snapshot. The key is sent on standard input and the
   child environment has only `PATH`, `HOME`, locale variables and the opaque source snapshot:
   no GitHub token and no OpenRouter key.
2. **Model loop (in parallel with the tests).** The model receives the description, the
   unresolved review threads, the changed-file list and the diff (or only the list when the diff
   is over 120,000 characters). Every diff line and every file line it reads carries its head
   line number, so its anchors do not drift. Tools: `list_files`, `read_file`, `search`,
   `get_file_diff`, `submit_review`. No write, execution or network tool exists; `..`, absolute
   paths, `.git/` and symbolic links are refused. An invalid `submit_review` (unknown verdict,
   empty summary, finding without title or body, anchor that is not a commentable head line) goes
   back to the model with the error and the valid line ranges, twice at most. There is no limit on
   the number of findings or on text length. The missing shell, network, test and CI access are
   inherent sandbox limitations, so they do not by themselves make a review incomplete. The model
   records those runtime or external verification limits in its summary and uses `no_blockers` when
   its repository inspection found zero confirmed findings, or `needs_attention` when it found a
   finding or a confirmed concern without a truthful inline anchor.
3. **Publish (last step).** After the pull-request tasks have finished, the workflow reads the
   trusted reviewer captured by the runner before the pull-request tasks ran and pipes the reviewer
   directly to an isolated system Python interpreter. The model result is accompanied by an
   asymmetric signature made with a private key generated in the start step. The private key reaches
   the model only on its standard input. Publish receives only the public key through a step output,
   never through a task environment.
   Publish verifies that signature and the trusted repository, pull-request and head identity before
   using `result.json`, so a task rewrite or replay becomes an incomplete review. It reconstructs
   launch state from runner-retained step outputs rather than the task-writable `state.json`. It never consults the task-writable Git object store or rewrites the file used by the
   still-running model loop. It uses absolute system
   binaries, a fixed system `PATH`, startup files disabled and a minimal publish environment, so
   task changes to `GITHUB_PATH`, `BASH_ENV` or dynamic-library preload variables cannot choose the
   decoders or interpreter. If source decoding fails, the step writes an explicit incomplete-review
   annotation and job summary. The command waits for the result, never
   beyond the time limit counted from the launch (it then stops the loop). It stops without
   publishing if the pull request has moved to a newer commit. Otherwise it rewrites the single
   summary comment and posts one
   `COMMENT` review for the head commit with the inline findings on the right-hand side. A finding
   whose path and title match an unresolved thread of the reviewer is not reposted; the summary
   lists it under "Still open in earlier inline threads, not reposted:".

`@mentions` are neutralized and HTML comments and forged markers removed. OpenRouter keys
(`sk-…`), bearer tokens and GitHub tokens (`ghp_…`, `ghs_…`, `github_pat_…`) are replaced by
`[redacted]` in logs and published text; nothing else is masked, so code such as `org_id` reaches
the model and the review intact. OpenRouter's own error text is never copied: causes use fixed
wording with the HTTP status.

A regular expression given to `search` runs in a child process stopped after 8 seconds; a
pattern that backtracks without end (`(a|aa)+$`) comes back to the model as a tool error. Line
numbers split on `\n` only, as Git and GitHub do.

## Result of the check

| Case | `ci` job | Published |
|---|---|---|
| Complete review, with or without findings | green | summary + review |
| Reviewer snapshot or startup failure | red after the task suite completes | summary "⚠️ Review incomplete — human review required" with the cause |
| Review incomplete: model or provider down, rate limit, credit exhausted (402), key rejected (401), time limit reached before `submit_review` completes, output still invalid after two corrections, anchor refused by GitHub (422), or the model reports an uninvestigated material repository gap | red, last step only | summary + review "⚠️ Review incomplete — human review required" with the cause |
| Review impossible to post after three tries (GitHub API error) | red, last step only | summary rewritten as "⚠️ Review incomplete — human review required" with the cause, no review |
| `OPENROUTER_API_KEY` secret missing for a human's pull request | red, last step only | nothing |
| Bot pull request without secrets (Dependabot) | green, warning | nothing |
| Head already has a complete review (pull request reopened), first attempt | green, notice | nothing new |
| Re-run of the job (`run_attempt` > 1) | as above | new review, even for a reviewed head |
| Pull request superseded by a newer commit | green, notice (usually cancelled first) | nothing |

The error message of the last step always says that the failure comes from the AI reviewer, not
from the tests. OpenRouter: 401 and 402 are not retried; 408, 429 and every 5xx are, honouring
`Retry-After`. GitHub: every call, reads and writes, is tried up to three times with a growing wait
on network errors, 5xx and rate limits (429, or 403 with rate-limit headers). Posting a comment or
a review is not idempotent: before each new try the script checks whether the previous one was in
fact accepted, and never posts twice.

Triggers are those of `ci.yml`: a pull request opened, reopened or given a new commit, drafts
included. Marking a draft ready for review does not start a run, since every commit of the draft
was already reviewed.

Formats, as in Themis' deep review:

- Header `## 🤿 Deep review — DeepSeek agent`, then one verdict: `✅ **No blockers identified in
  this pass**`, `🔍 **Needs a closer look**` or `⚠️ **Review incomplete — human review
  required**`, followed by ` — N finding(s)`. The script recounts N and turns a clean verdict with
  findings into "Needs a closer look".
- Inline findings: 🔴 near-certain bug or leak, 🟠 probable bug or risky compatibility change,
  🟡 precise doubt for a human. English only, no style remarks.

**Merge blocking.** Branch protection and rulesets are not available on this plan for a private
repository (`gh api repos/gitfacet/gitfacet/branches/main/protection` answers HTTP 403, "Upgrade
to GitHub Pro or make this repository public"). A red check is therefore visible but does not
block the merge button.

## Setting the secret

`OPENROUTER_API_KEY` is a repository secret (Settings, Secrets and variables, Actions). Use a
dedicated key with a spending limit, used for nothing else.

```sh
gh secret set OPENROUTER_API_KEY --repo gitfacet/gitfacet   # prompts for the value
```

## Variables

Repository variables, all optional:

| Variable | Default | Purpose |
|---|---|---|
| `GITFACET_REVIEW_MODEL` | `deepseek/deepseek-v4.1-flash-1214` | OpenRouter model; `deepseek/deepseek-v4-pro-0813` is the stronger, about 15 to 20 times dearer option. Cloudflare and Inferact vLLM do not serve it, so switching to it also requires a `GITFACET_REVIEW_PROVIDERS` list of providers that do |
| `GITFACET_REVIEW_REASONING_EFFORT` | `high` | `reasoning.effort` sent to OpenRouter; `none` omits it |
| `GITFACET_REVIEW_PROVIDERS` | `cloudflare,inferact-vllm` | Ordered comma-separated OpenRouter provider slugs |
| `GITFACET_REVIEW_QUANTIZATIONS` | `fp8,mxfp8,fp16,bf16,fp32,unknown` | Allowed OpenRouter quantizations (`any` or `none` omits the filter) |
| `GITFACET_REVIEW_MAX_SECONDS` | `600` | Time limit counted from the launch of the model loop |

Other limits (environment of the start step): 60 model turns (`GITFACET_REVIEW_MAX_TURNS`),
3,000,000 cumulative input tokens (`..._MAX_INPUT_TOKENS`), 20,000 characters per tool result
(`..._MAX_TOOL_CHARS`), 32,000 output tokens per call, reasoning included
(`..._MAX_OUTPUT_TOKENS`), 120,000 characters of inline diff (`..._INLINE_DIFF_CHARS`). Near a
limit, or with less than a quarter of the time left (two minutes at least), the model is told to
submit and `submit_review` becomes mandatory.

## Data sent to OpenRouter

Every request carries `provider: {data_collection: "deny", zdr: true, require_parameters: true}`
plus the provider allowlist and order (`cloudflare`, then `inferact-vllm` by default) and
`quantizations` unless `GITFACET_REVIEW_QUANTIZATIONS` is `any` or `none`. OpenRouter routes only
to allowlisted endpoints that neither store nor train on the data and that support every parameter
of the request (tools, reasoning). If none qualifies, the review is incomplete and names this
policy. The request contains the system prompt, the repository instructions, the
pull-request title and description, review threads, the diff and the files the model chooses to
read.

## Local run

From a clone holding the base and head commits (for example after
`git fetch origin refs/pull/<n>/head`), with an event file built from the pull request:

```sh
gh api repos/gitfacet/gitfacet/pulls/<n> | jq '{pull_request: ., repository: {full_name: "gitfacet/gitfacet"}}' > /tmp/event.json
OPENROUTER_API_KEY=... GH_TOKEN="$(gh auth token)" \
  python3 -I scripts/ai-review/review.py run --dry-run --force --work /tmp/ai-review --event /tmp/event.json
```

`--dry-run` posts nothing: the summary and review are written to `/tmp/ai-review/publication.json`
and printed. The subcommands `prepare`, `review` (key on standard input) and `publish` can also be
run one by one.

## Measured cost and duration

Local runs on 2026-12-11, effort `high`, nothing published:

| Pull request | Model | Turns | Input tokens (cached) | Output tokens (reasoning) | Cost | Duration |
|---|---|---|---|---|---|---|
| #73, 1 file, 3 lines | flash-1017 | 16 | 667,842 (557,312) | 22,113 (20,011) | $0.013 | 231 s |
| #73 | pro-0813 | 18 | 697,664 (632,832) | 20,790 (17,959) | $0.213 | 193 s |
| #87, 19 files, 2,010 lines | flash-1017 | 17 | 642,963 (478,720) | 19,413 (17,316) | $0.022 | 81 s |
| #87 | pro-0813 | 18 | 964,467 (883,968) | 58,412 (55,559) | $0.428 | 334 s |

Each run produced one specific, evidenced finding; the two models found different, equally
plausible problems. Flash is the default: one to two cents per review against twenty to forty for
pro. The runner time is mostly hidden behind the tests; on a short `ci` run the last step can wait
up to the time limit (10 minutes, $0.06 on a GitHub-hosted runner).

## Threat model

- Test and build shards run pull-request code and its dependencies (build scripts, tests, npm
  packages) in separate jobs that never receive `OPENROUTER_API_KEY` or `pull-requests: write`.
- The reviewer runs in its own isolated `ai-review` job on pull requests only: no pull-request
  test or build runs on that runner, and its `review.py` and `review-agent.md` sources are staged
  from the base commit via `/usr/bin/git show` before exposing secrets.
- A same-repository collaborator can still change `ci.yml` itself. Forks are disabled, so only
  collaborators reach the secret. The key is dedicated and capped, the token cannot push code
  (`contents: read`), and the reviewer only posts `COMMENT` reviews, never approvals.
- `OPENROUTER_API_KEY` is limited to the `ai-review — start in the background` step and passed to the
  model process on standard input (never in that process's environment);
  `tests/ci/verify-dist-and-workflows.sh` checks that it appears only in that step of the isolated
  `ai-review` job.
- The `pull-requests: write` permission is scoped to the `ai-review` job only; all shards and the
  final `ci` aggregator keep `contents: read`.
- The repository setting "Allow GitHub Actions to create and approve pull requests" is off
  (`can_approve_pull_request_reviews: false`), so even code that misuses the token cannot approve
  a pull request.
- The model reads untrusted text. Its tools cannot write or execute anything, and its output is
  validated and neutralized before publication. A prompt injection can at worst produce a
  misleading review.

## Incremental reviews and provider policy

After a completed review, a later push can use incremental mode. The reviewer stages `delta.diff`
from the previously reviewed commit to the current head and `previous_summary.md` when the summary
belongs to that commit. A merge or rebase that advances `main` includes the full pull-request diff
for files touched by both sides and excludes unrelated main-only files. Missing commits, a diverged
base, same-head reruns, control or instruction changes, reverted overlaps, empty or oversized deltas
fall back to a full review. The job summary includes a `mode` row describing the choice.

Lockfiles and generated files are filtered from the inline diff before the 120,000-character limit
is applied. They remain in the changed-file table and are available through `get_file_diff` and
`read_file`, including for inline anchor validation. Scoped `AGENTS.md` and `CLAUDE.md` files are
loaded from the merge base for every changed-file directory. Unresolved review threads fetch the
root comment and the newest replies, rendering up to the three latest replies in the first prompt.

`GITFACET_REVIEW_QUANTIZATIONS` defaults to `fp8,mxfp8,fp16,bf16,fp32,unknown`. Set it to `any` or
`none` to omit the filter, or provide a comma-separated list. `GITFACET_REVIEW_PROVIDERS` defaults
to `cloudflare,inferact-vllm`, tried in that order; an override replaces the allowlist and its
order. Every choice keeps strict zero-data retention, `data_collection: deny`, and required request
parameters.

## Differences from Themis' deep review

Behaviour follows Themis' deep review wherever no decision was taken here. Deliberate
differences:

- Runs in its own isolated `ai-review` job inside `ci.yml` instead of its own separate workflow.
- A standard-library Python loop with read-only tools instead of the Pi coding agent with a
  shell.
- Incremental commit-diff review resumes context from the previous completed head, while no
  Actions-cache session is persisted between pushes; earlier findings are still matched by path and title.
- Time limit of 10 minutes instead of 45 (investigation) and 55 (publication).
- No `/deepreview` comment command: re-run the `ai-review` job instead.
- Concurrency follows `ci.yml` (a newer push cancels the run); Themis queues runs per pull request
  without cancelling.
- A bot pull request without secrets is skipped green with a warning; Themis turns it red.
- An anchor refused by GitHub makes the review incomplete; Themis relaunches the model once.
- No run when a draft is marked ready for review (`ready_for_review`): `ci.yml` does not listen
  to it, and adding it would rerun the whole CI for commits whose review is already published.

## Known limitations

- Links, raw HTML and `#123` references written by the model are published as is; only
  `@mentions`, HTML comments and markers are neutralized.
- A rare race: if a commit is pushed between the summary comment update and the review post, the
  summary may briefly describe the older head; the next run rewrites it.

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

The `ai-review` job has its own workflow variable, `GITFACET_REVIEW_RUNNER` (`ubuntu-latest` by
default). This repository sets it to the self-hosted `mba-m1-arm64` runner; see
[Continuous integration](ci.md) for what that changes.
