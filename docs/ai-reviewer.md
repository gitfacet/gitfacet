# GitFacet AI pull-request reviewer

GitFacet runs a read-only, model-assisted pull-request review on every pull-request head event. The workflow follows the deep-review shape used by Themis while keeping the execution boundary smaller:

1. The reusable workflow runs from a trusted immutable revision on `main`.
2. It fetches the exact base, merge-base, and head commits and stages the full unified diff.
3. It materializes changed blobs as review context without running code from the pull request.
4. `scripts/gitfacet_ai_review.py` sends the review material to OpenRouter and requires a structured JSON response.
5. The runner validates every finding against a changed or visible-context line in the diff, checks that the head has not moved, and publishes one atomic GitHub review.

The default model is `deepseek/deepseek-v3.2`. Set `GITFACET_REVIEW_MODEL` to another OpenRouter model when a new DeepSeek or another Chinese coding model becomes preferable.

## Configuration

Create the protected `ai-review` environment, then add its secret from a workstation that is already authenticated to GitHub. The token value stays in GitHub Actions and is never committed:

```sh
gh secret set GITFACET_REVIEW_OPENROUTER_API_KEY --env ai-review --repo gitfacet/gitfacet
```

The workflow accepts two optional repository variables:

| Variable | Default | Purpose |
|---|---|---|
| `GITFACET_REVIEW_MODEL` | `deepseek/deepseek-v3.2` | OpenRouter model identifier |
| `GITFACET_REVIEW_RUNNER` | `ubuntu-latest` | GitHub Actions runner label |

The review job needs `contents: read` and `pull-requests: write`. It does not need repository code execution, deployment credentials, or an upstream GitHub token. The pull-request entry workflow skips fork branches because GitHub does not expose the protected environment secret to them.

## Runner cost comparison

The prices below were checked on December 11, 2026. They are list prices and should be rechecked before choosing a paid plan.

| Provider | Linux execution model | Published price | Fit for this workflow |
|---|---|---:|---|
| GitHub Actions | Standard hosted Linux runner | `$0.006/min` for a 2-core x64 runner on private repositories; public repositories remain free | Default and zero setup |
| Blacksmith | Hosted GitHub Actions-compatible runners | x64 starts at `$0.004/min`; 3,000 minutes/month are included on the pricing page | Lowest-friction hosted replacement; use the runner label supplied by the Blacksmith account |
| Namespace | Managed GitHub runners and ephemeral environments | Linux compute starts at `$0.004/min` for the published 4-vCPU/8-GB shape; usage is expressed in unit minutes | Good fit when the organization wants larger isolated Linux shapes |
| Depot | Managed GitHub Actions runners and sandboxes | `$20/month` Developer plan includes 2,000 sandbox minutes and 2,000 GitHub Actions minutes; extra runner usage is `$0.006/min` | Useful when sandbox and build minutes are both needed; not the lowest fixed cost for occasional reviews |
| Actuated | Self-hosted Firecracker-based runners | `$150/month` for the first server and `$125/month` for each additional server, with unlimited build minutes | Appropriate for sustained volume and a managed server, not for a small review workload |
| Backblaze B2 | S3-compatible object storage | Starts at `$6.95/TB/month` on the current pricing page | Storage for logs or checkpoints; it does not provide the compute runner used by this workflow |

Blacksmith is the first provider to evaluate for GitFacet because it keeps the GitHub Actions workflow contract and publishes a lower x64 minute rate than GitHub's standard private Linux runner. Keep `ubuntu-latest` until the organization's Blacksmith runner label and billing account are ready, then set `GITFACET_REVIEW_RUNNER` as a repository variable. The workflow itself does not need a code change for that switch.

Sources:

- [GitHub Actions billing and runner rates](https://docs.github.com/en/billing/managing-billing-for-your-products/managing-billing-for-github-actions/about-billing-for-github-actions)
- [Blacksmith pricing](https://www.blacksmith.sh/pricing)
- [Namespace pricing](https://namespace.so/pricing)
- [Depot pricing](https://depot.dev/pricing)
- [Actuated pricing](https://actuated.dev/pricing)
- [Backblaze B2 pricing](https://www.backblaze.com/cloud-storage/pricing)

## Review behavior

The public entry workflow uses `pull_request` and delegates to a reusable workflow pinned to an immutable revision on `main`. Fork branches are skipped because GitHub does not expose the protected environment secret to them. Pull-request files are treated as text. No pull-request action, hook, build script, or test is executed by the reviewer job.

The model receives the pull-request description, changed-file manifest, exact diff, changed-file snapshots, and the trusted root instructions. It must return a JSON object with a verdict, summary, and inline findings. The Python script rejects findings whose path or line is outside the staged diff. A moved head is discarded before publication, and a review is published at most once for a given head SHA.

An incomplete model response is published with an explicit human-review verdict and fails the job. Add the workflow as a required check only after the repository secret is configured and one review has been observed on a test pull request.
