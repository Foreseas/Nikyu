# Correctness, limits, recovery and privacy

## Correctness and limits

- Count the final compacted text, including its recovery marker. Emit the original if that candidate does not reduce both text tokens and bytes under the selected encoding.
- `cl100k_base` and `o200k_base` count ordinary text exactly for those encodings. `estimate` uses bytes divided by four, rounded up; it cannot guarantee savings for a model. Nikyu does not infer a tokenizer from an arbitrary model name.
- A model can consume the output without special training. Its application still needs an integration point. These counts exclude provider message framing, tool schemas, caching, and output tokens.
- `--max-tokens` requires an exact supported encoding. If protected output will not fit, return an error instead of silently truncating it.
- `run` executes argv directly, without implicit shell interpretation. stdout and stderr remain separate, but buffering changes timing and does not preserve their cross-stream interleaving. Shell syntax requires explicitly launching a shell.
- Each captured stream is bounded to 16 MiB. Larger streams replay their buffered prefix and continue as raw passthrough. Binary streams pass through unchanged. A buffered stream that is invalid UTF-8 without NUL bytes is also passed through unchanged, and `run` then prints a notice on stderr. A storage or compression failure emits the already captured original, without rerunning the command.
- `--timeout-seconds` returns 124; interruption returns 130. Process groups on Unix and job objects on Windows allow terminating descendants. This wrapper is intended for finite commands, not detached services.

## Recovery and privacy

By default, records live in the user's local application-data directory, outside the checkout, partitioned by canonical project path and session. `doctor` prints the location. An explicit `--store PATH` overrides it; exclude that directory from version control yourself.

Originals are stored only for changed outputs. Unchanged eligible output produces metadata without its raw content. The default session quota is 128 MiB and recovery expires after 24 hours. Expired records are deleted by `prune`, and by writes at most once per minute per session (or immediately when the quota would otherwise be exceeded); there is no background cleanup daemon. Archived content is not encrypted. Unix-created directories/files use restrictive permissions; Windows uses inherited filesystem permissions. There is no telemetry.

Recovery handles are random and session-scoped, and recovered content is checked against SHA-256. Content recovery (`read`, `nikyu_read`, `nikyu_export`) and single-handle deletion (`rm`, `nikyu_delete`) stay strictly session-scoped; cross-session `--all-sessions` / `sessions` commands expose metadata or verification status only, while `prune --all-sessions` and `sessions rm` perform explicit cross-session cleanup under the same store root. This is not a sandbox against other processes running as your own OS account. See [the contracts](CONTRACTS.md).
