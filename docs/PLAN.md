# Foreseas/Nikyu — proposed repository and product plan

Prepared 2026-09-27. Accepted design proposal. See README.md and ROADMAP.md for current implementation status. Targets below are not measured performance claims.

**Recommendation:** name the project **Nikyu**, with a Rust core and an initial focus on reducing the tool output consumed by coding agents. Expand the same core into document selection and application integrations after demonstrating savings without unacceptable quality loss.

Proposed description: **Local context optimization for LLMs. Reduce token use, preserve critical evidence, and retrieve details on demand.**

**1. Name and identity**

| Candidate | Connection | Assessment |
| --- | --- | --- |
| **Nikyu** | Kuma's Nikyu Nikyu no Mi; his ability includes compressing a large volume of air into a small bubble. | Recommended: short and relevant to compression. |
| Kuma | The character behind the ability. | Memorable, but an established service-mesh project already uses this name. |
| Ursus | Kuma's Ursus Shock technique. | Strong compression connection; the One Piece reference is less immediately recognizable. |

The [official character profile](https://one-piece.com/character/Bartholomew_Kuma/index.html) identifies Kuma's fruit; the [technique description](https://onepiece.fandom.com/wiki/Nikyu_Nikyu_no_Mi) explains the air compression. [Kuma's existing software project](https://kuma.io/) makes Nikyu my preferred software name. This is a naming recommendation, not confirmation that registry names or private repositories are available.

Proposed repository: `Foreseas/Nikyu`. Proposed executable: `nikyu`. Use a simple original paw/compression symbol if branding is added later. Keep ordinary feature names such as `compact`, `read`, and `stats` so the interface remains understandable without knowing One Piece.

**2. What the product should promise**

Optimize the amount of context an application sends to a model while keeping the information needed to finish its task. Evaluate the entire task, including extra retrieval calls, retries, and output tokens.

Three separate measurements matter:

- Context reduction: fewer tokens occupy the model's context.
- Billed-cost reduction: lower actual usage charges, accounting for provider caching and all additional calls.
- Runtime improvement: lower total latency after including local processing and recovery.

One does not establish the others. A smaller prompt that makes an agent repeat work can lose overall. Provider caching also has different economics from removing context: for example, Claude cache hits require identical prompt segments. Stable content should stay stable rather than be rewritten every turn. See [Claude's cache documentation](https://platform.claude.com/docs/en/build-with-claude/prompt-caching).

“For any LLM” means the core emits ordinary text or structured context that does not require model training. Integration still requires access to the application's tool results or request construction. It cannot automatically intercept every closed chat application, and exact token accounting requires support for the target model. Treat images, audio, signed reasoning blocks, and unknown provider fields as opaque until a specific adapter supports them.

**3. Initial scope and existing work**

Start with coding-agent tools because their outputs are structured enough to optimize deterministically and test precisely.

[RTK](https://github.com/rtk-ai/rtk) already filters common development commands, and [Context Mode](https://github.com/mksglu/context-mode) already combines context storage with retrieval. Use both as benchmark baselines where their interfaces overlap. Their published savings describe their workloads; they are not evidence of Nikyu's performance.

Nikyu's proposed emphasis is explicit preservation contracts for each transformation, source-linked recovery, model-specific accounting, and complete-task evaluation. These are design priorities to prove, not claims of unique or superior capabilities.

**4. Architecture**

```mermaid
flowchart LR
    A[CLI or application adapter] --> B[Typed content blocks]
    B --> C[Local optimizer]
    B --> S[Scoped original-content store]
    C --> D[Preservation and token checks]
    D --> E[Compact context for the model]
    E --> F[Read or search omitted details]
    F --> S
    D --> G[Usage report]
```

Represent content as blocks carrying type, source identifier, source version, role, trust level, retention policy, and protected spans. Do not flatten trusted instructions and untrusted tool data into an undifferentiated string. Protection should come from the caller or a specific parser, not solely from a heuristic guessing what matters.

The core returns compact content plus an omission manifest, source references, tokenizer identity, count provenance, and the transformation version. A concise manifest belongs in model context; verbose diagnostics belong in the local report.

The default processing path uses no LLM, GPU, network request, or embedding service. Use a bounded parser and local storage. Add optional learned compression only after it beats this baseline on relevant workloads.

**5. First release: useful, bounded capabilities**

| Capability | Proposed behavior | Preservation rule |
| --- | --- | --- |
| Test results | Aggregate passing cases; retain failed assertions, failures, and useful locations. | Preserve exit status, failed-test identities, and the evidence needed to diagnose each failure. |
| Build and lint output | Group repeated diagnostics with counts and locations. | Keep distinct errors, warnings, and severity; do not merge differing values. |
| Repeated logs | Collapse exact repeated records when the format supports doing so. | Keep repetition count and relevant occurrence times; preserve distinct events and ordering information. |
| Search results | Group hits by file and return bounded matching excerpts. | Preserve paths, line references, total-match information, and a recovery route. |
| Git output | Compact status and log metadata; provide diff indexes with exact hunk retrieval. | A diff summary must not masquerade as a complete patch. Keep requested patch content exact. |
| Structured data | Offer explicit field projection and readable tables for supported schemas. | Do not silently drop arbitrary fields or modify numbers, identifiers, nulls, or string values. |
| Savings report | Compare original and emitted content using the selected tokenizer. | Separate estimates from measured counts and local reductions from provider usage. |

Start with a small supported set: Git status/log, pytest, one JavaScript test runner, one linter, and generic repeated logs. Add parsers based on observed token volume rather than a long checklist of integrations.

Code, exact quotations, identifiers, URLs, numeric values, and user-selected spans need appropriate protection. Do not apply generic whitespace stripping to code or silently rewrite instructions into abbreviated prose. Transformation output must make partial coverage visible.

**6. Recovery and conservative behavior**

- Keep originals in a project/session-scoped local store before replacing content with a reference. Use source hashes and parser versions to avoid stale reuse.
- Return a short explanation of what was omitted and a stable handle supporting bounded line/chunk retrieval. Never claim a model can infer omitted content from a hash.
- Store source content as untrusted data; recovery must not promote it into system instructions or grant new tool authority.
- Use access controls, storage quotas, and configurable expiry. Avoid raw-content telemetry; expose cleanup and ephemeral-session modes. Expired handles return an explicit error.
- If the parser is uncertain, a preservation check fails, storage fails, or the result grows under the selected tokenizer, retain the original when the caller's budget permits. Otherwise return an explicit cannot-fit result for the caller to resolve.
- Execute a wrapped command once. Compression or storage failure must never rerun it. Preserve argument boundaries, exit code, stdout/stderr identity, cancellation, and timeouts.
- Unknown or interactive commands pass through. Bound memory use on large output; default streaming semantics must not imply that buffered summaries are instantaneous.

Keeping an original makes omissions recoverable; it does not make a lossy view lossless. A model might fail to request the missing detail. End-to-end evaluation must test that risk.

**7. Token budgeting and history**

For application adapters, count the fully serialized request, including tool schemas and message framing. Reserve room for the requested response, provider-specific overhead, and uncertainty. Preserve pinned instructions and complete tool-call/result relationships. If required content alone exceeds the budget, report that condition rather than silently deleting constraints.

Prefer verified local tokenizers when available. For other models, support an explicitly enabled provider counting endpoint or clearly labeled estimates. Cache counts by content hash, tokenizer version, model configuration, and serialization version. Estimates must not be advertised as hard context-limit guarantees.

Optimize new content once before appending it to history. Cross-turn references are only valid if their source remains available through retrieval or in the actual retained context. Reset that state after host compaction; never assume the model remembers omitted history.

Later, compact older history into a sourced record of decisions, constraints, unresolved questions, and recent changes. Preserve current instructions and unresolved exchanges. A summary cannot be guaranteed to preserve every subtle dependency; enable it separately and measure recovery failures. Anthropic discusses both useful compaction patterns and the risk of losing critical context in its [context-engineering article](https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents).

**8. Later capabilities**

1. Add query-driven document selection: lexical retrieval first, source-linked chunks, bounded relevant excerpts, and expansion on demand. Introduce embeddings or reranking only when evaluation demonstrates their value.
2. Add host-controlled conversation compaction and provider cache accounting. Keep mutable material out of otherwise stable prefixes where request semantics permit.
3. Add Python and TypeScript clients to the same versioned local protocol. Provider adapters must preserve their native message semantics; a generic HTTP proxy is a separate project milestone.
4. Experiment with an optional local learned compressor for unprotected prose. [LLMLingua-2](https://arxiv.org/abs/2403.12968) provides a relevant token-classification approach and evaluation baseline. Its published results do not imply equal savings or fidelity on our inputs.

Defer semantic response caching, automatic model substitution, output rewriting, and multimodal compression. They introduce separate correctness questions and are not required to establish a strong initial product.

**9. Implementation and interfaces**

Use Rust for the core and command-line binary: one implementation for parsing, policy, recovery, and accounting, with native builds for Windows, Linux, and macOS. Use SQLite for local metadata and retrieval once persistent storage is needed. Keep bindings and transport adapters thin.

Suggested eventual layout:

```text
crates/core/          typed blocks, transforms, budgets, provenance
crates/cli/           command wrapping, compact, read, stats
crates/store/         original content, expiry, source versions
crates/mcp/           bounded agent tools
adapters/            explicitly supported host integrations
benchmarks/          fixtures, paired tasks, baselines, reports
docs/                contracts, architecture, integration guides
```

Proposed commands below are interface examples, not implemented commands:

```text
nikyu run -- pytest -q
nikyu compact build.log --format build --tokenizer <supported-id>
nikyu read <handle> --lines 80:130
nikyu stats --session <session-id>
nikyu doctor
```

Integrations should intercept eligible results before they enter the model's context. Calling a compression tool after the full original is already in context does not recover those tokens. Keep the MCP interface small so tool definitions do not consume the savings. Existing execution permissions must remain with the host.

**10. Benchmarks and release criteria**

Create fixtures containing long successful runs with a single buried failure, similar errors with differing identifiers, contradictory evidence, exact code and quotes, Unicode, large numbers, malformed structured data, and stale recovery handles. Use synthetic or explicitly approved material so private projects are not published as benchmarks.

Compare unmodified input, simple truncation, Nikyu, and applicable existing tools using the same frozen tasks. Evaluate at least three model families, including a local model when practical. Pin model versions/settings and publish enough configuration to reproduce results. Repeat stochastic tasks and report uncertainty.

Measure all request and response tokens, cache reads/writes, preprocessing and summary calls, retrieval overhead, retries, task completion, critical-information retention, runtime, and memory. Compute cost from versioned provider rates and actual usage categories. Track local-model compute separately from API billing.

Proposed engineering targets, which remain unmeasured:

- At least 50% median reduction on the predefined verbose-tool-output suite.
- At least 20% lower complete-task token use on the selected agent suite, including recovery and retries.
- Zero protected-field or command-execution invariant failures in contract tests.
- No more than a 2 percentage-point decrease in task success as a candidate quality margin; use paired evaluation and a suitably powered confidence interval before claiming non-inferiority. A small pilot cannot establish this.
- Under 20 ms p95 transformation overhead for a 100 KB supported output on a recorded reference machine, excluding child-command runtime. Publish cold startup and token-counting overhead separately.

If an optimizer does not clear the quality gate, keep it experimental or disable it for the affected workload. Small, already concise inputs should usually remain unchanged. Percentages must always name their workload and denominator.

**11. Delivery sequence**

| Milestone | Deliverable | Exit condition |
| --- | --- | --- |
| Foundation | Repository, README, contracts, representative corpus, baseline runner, CI. | Baseline reports are reproducible and implementation scope is explicit. |
| First working release | Rust core, CLI, initial parsers, original recovery, tokenizer-aware local report. | Contract tests and CLI process-behavior checks pass on Windows/Linux/macOS. |
| Agent integration | Small MCP surface and one verified integration into an existing Foreseas workflow. | Paired tasks demonstrate net savings and acceptable task quality. |
| Broader context support | Documents, application clients, supported provider accounting. | Each adapter has a tested compatibility boundary and measured overhead. |
| Optional advanced compression | History compaction and learned prose compression. | Each feature beats the prior baseline after accounting for its additional cost and risk. |

Build the foundation and a narrow vertical slice before a dashboard, broad automatic setup, or dozens of provider integrations. Publish benchmark results alongside releases.
