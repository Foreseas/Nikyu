# MCP

Run `nikyu mcp --root /absolute/project/path` in a host that supports stdio MCP. It exposes:

- `nikyu_file`: read and compact a UTF-8 file before its contents enter model context.
- `nikyu_read`: retrieve exact original lines by handle.
- `nikyu_stats`: inspect local recorded output metrics.

The server confines file access to the configured root, including after symlink resolution. It does not execute commands. Requests are limited to 1 MiB per line including the line terminator, source files to 16 MiB, and responses to 128 KiB of text. A larger request line is discarded and answered with JSON-RPC error -32600 and a null id, even for a notification, because its id cannot be read reliably; the server keeps running. Lines may end in LF or CRLF, and a final message without a line terminator is still processed. Request line ranges for larger results. A range that ends after the last line returns up to the last line; `nikyu read --lines` then notes this on stderr, while MCP results stay exact text without a note. A handle for a selected range refers to that archived range, starting at line 1.

Use the [generic MCP configuration example](../examples/mcp.json), replacing the project root. It assumes the globally installed `nikyu` is on PATH (see the [README](../README.md#use-it-from-an-mcp-host)); if the host does not search PATH, put the absolute path of the binary in `command`. This does not install or modify any host configuration. Compacting text after it has already entered the conversation does not reclaim those tokens.

