# Delivery status

The first implementation contains the Rust core, CLI, local original store, exact text encoding counts, MCP file/recovery tools, contract tests, and a reproducible synthetic benchmark.

JSON formatting removal preserves every value as received. The initial implementation passed the three-platform CI matrix.

Next work is ordered by evidence from real usage:

1. Run paired agent tasks with and without Nikyu in a real agent host. Freeze task inputs, record versions, include recovery calls and retries, and score task completion before publishing savings claims.
2. Improve parsers using representative fixtures. Ruff currently only deduplicates consecutive exact diagnostics; broader grouping, Git log/diff indexes, and structured-field projection need separate preservation contracts.
3. Extend host coverage to more agent hosts using measured workloads and explicit preservation contracts.
4. Add source-linked document selection and thin Python/TypeScript clients to the same core. Reassess SQLite once retrieval queries justify replacing the simple atomic file store.
5. Evaluate conversation compaction and optional learned prose compression against the deterministic baseline. Include startup, inference, recovery, and quality costs.

The design targets in [the accepted proposal](PLAN.md) remain targets. Whole-task token savings and model-quality non-inferiority have not yet been established. Package-registry publication follows validation.
