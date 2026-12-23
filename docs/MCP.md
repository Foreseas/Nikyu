# MCP

Run `nikyu mcp --root /absolute/project/path` in a host that supports stdio MCP. It exposes:

- `nikyu_file`: read and compact a UTF-8 file before its contents enter model context, select a line range or leading/trailing lines (`head_lines`, `tail_lines`), or filter lines with a regular expression or literal substring (`grep`, `context`, `before_context`, `after_context`, `ignore_case`, `fixed_strings`, `invert_match`, `max_matches`, `count_only`).
- `nikyu_read`: retrieve exact original lines by handle, optionally bounded by line range, leading/trailing lines (`head_lines`, `tail_lines`), or filtered with a regular expression or literal substring (`grep`, `context`, `before_context`, `after_context`, `ignore_case`, `fixed_strings`, `invert_match`, `max_matches`, `count_only`).
- `nikyu_info`: inspect metadata for one stored handle in the current session (or across all local sessions when `all_sessions: true`, read-only with no locks; returns `session_id` alongside `status`, `format`, `source_lines`, byte and token counts, `sha256`, timestamps) without loading the archived payload into context.
- `nikyu_list`: list handles in the current session (or across all local sessions when `all_sessions: true`, read-only with no locks), newest first, with size and format metadata (`limit`, default 20, `0` for all; optional `format` filter and `include_expired: true` to include unpruned expired handles).
- `nikyu_stats`: inspect local recorded output metrics (pass `by_format: true` for a per-format breakdown and `all_sessions: true` to aggregate across all local sessions, read-only).
- `nikyu_verify`: verify integrity of stored records and archived originals in the current session (or across all local sessions when `all_sessions: true`, read-only with no locks) without modifying, quarantining, or deleting any files.
- `nikyu_prune`: delete expired records and expired orphans in the current session and return a structured breakdown of removed files and reclaimed bytes (pass `dry_run: true` to preview without deleting anything; pass `all_sessions: true` to prune across all local sessions and remove empty inactive session directories).
- `nikyu_doctor`: run read-only local diagnostics for the server and store (`version`, `transform_version`, store path/status, session, tokenizer, formats, limits).
- `nikyu_count`: count local `o200k_base` tokens, bytes, and lines for a UTF-8 `text` string without writing to the store.
- `nikyu_export`: stream an archived original (including payloads > 1 MiB) atomically to a file strictly within the configured `--root` (rejects traversal `..`, symlinks, and existing files unless `overwrite: true`), returning `{"handle", "path", "bytes"}` without flooding context.
- `nikyu_delete`: delete a single stored handle (metadata and archived original) from the current session, returning `{"handle", "deleted": true, "freed_bytes"}` (or `isError: true` if invalid/not found).
- `nikyu_sessions`: list all local sessions in the configured store (read-only, newest first) with `session_id`, `records`, `active_records`, `expired_records`, `total_bytes`, `last_updated_unix`, and `current`.
- `nikyu_delete_session`: delete an inactive local session and all of its stored records/files, returning `{"session_id", "deleted": true, "removed_records", "removed_files", "freed_bytes"}` (refuses the currently active session, symlinks, invalid session IDs, and unknown sessions with `isError: true`; active-session matching is ASCII case-insensitive on all platforms to protect case-insensitive filesystems, so on case-sensitive filesystems a sibling session differing only in ASCII case, such as `Default` while `default` is active, cannot be deleted until another session is active).

Content recovery (`nikyu_read`, `nikyu_export`) and single-handle deletion (`nikyu_delete`) are strictly bound to the active session and do not accept `all_sessions`. Only metadata/integrity tools (`nikyu_sessions`, and `all_sessions: true` on `nikyu_list`, `nikyu_info`, `nikyu_stats`, `nikyu_verify`) inspect other sessions read-only, and only `nikyu_prune` (`all_sessions: true`) and `nikyu_delete_session` delete across sessions. The server confines file access to the configured root, including after symlink resolution. It does not execute commands. Requests are limited to 1 MiB per line including the line terminator, source files to 16 MiB, and responses to 128 KiB of text. A larger request line is discarded and answered with JSON-RPC error -32600 and a null id, even for a notification, because its id cannot be read reliably; the server keeps running. Lines may end in LF or CRLF, and a final message without a line terminator is still processed. Request line ranges for larger results. A range that ends after the last line returns up to the last line; `nikyu read --lines` then notes this on stderr, while MCP results stay exact text without a note. A handle for a selected range refers to that archived range, starting at line 1. A selected range never gets a summary of the whole output, such as `cargo test: all passed`, because lines outside the range are unknown.

Use the [generic MCP configuration example](../examples/mcp.json), replacing the project root; [host setup](#host-setup) below shows where each host reads it. This does not install or modify any host configuration. Compacting text after it has already entered the conversation does not reclaim those tokens.

## Host setup

With `nikyu` installed globally (see [INSTALL.md](INSTALL.md)) the host entry needs no repository path; only the project root changes per project:

```json
{
  "mcpServers": {
    "nikyu": {
      "command": "nikyu",
      "args": ["mcp", "--root", "/absolute/path/to/project"]
    }
  }
}
```

If the host does not search PATH, give the full path as `command`: `C:/Users/YOU/.cargo/bin/nikyu.exe` (Cargo install) or `C:/Users/YOU/AppData/Local/Programs/nikyu/nikyu.exe` (prebuilt) on Windows, `/home/YOU/.cargo/bin/nikyu` or `/home/YOU/.local/bin/nikyu` on Linux.

Where hosts take this entry (the formats come from each host's documentation and were not tested against these hosts here; check the host's current docs):

| Host | Setup |
| --- | --- |
| Claude Code | `claude mcp add nikyu -- nikyu mcp --root /absolute/path/to/project` |
| Cursor and other hosts with an `mcpServers` JSON file | `.cursor/mcp.json` in the project (Cursor), or the host's own settings file: the JSON above |
| VS Code | `.vscode/mcp.json`: the same entry under `"servers"` with `"type": "stdio"` |
| Codex | `~/.codex/config.toml`: `[mcp_servers.nikyu]` with `command = "nikyu"` and `args = ["mcp", "--root", "/absolute/path/to/project"]` |

The MCP server only reads files and recovers originals. To compact the output of commands, an agent has to run them through `nikyu run -- COMMAND` itself (for example from its instructions file); no host integration does that automatically yet.
