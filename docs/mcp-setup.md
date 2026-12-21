# MCP setup for agents

Chamfer exposes the same 55 tools over MCP (stdio and streamable HTTP), HTTP,
WebSocket, and the CLI. All surfaces submit typed operations through one
command bus with permission checks, atomic batches, read-back receipts, and a
shared undo history. MCP also exposes `tools/batch` (and HTTP
`POST /v1/projects/{project}/tools/batch`), which runs several tool calls in
one request with per-call results and stop-on-error; see
[Batched tool calls](#batched-tool-calls).

## Prerequisites

1. Install Chamfer and FFmpeg (`chamfer setup check --require`) — see
   [windows-install.md](windows-install.md) and
   [getting-started.md](getting-started.md).
2. Know the path to `chamferd.exe`:
   - MSI install: `%LOCALAPPDATA%\Chamfer\chamferd.exe`
   - Portable ZIP: `<extracted folder>\chamferd.exe`
   - Source build: `target\release\chamferd.exe`
3. Choose the project bundle path and a folder allowlist for media access.

## One-command client setup: `chamfer setup mcp`

Instead of editing client config by hand, generate (or merge) the MCP server
entry with the CLI:

```powershell
# Print the config without touching disk
chamfer setup mcp --client claude --print

# Merge into Claude Desktop's claude_desktop_config.json
chamfer setup mcp --client claude --project C:\work\MyVideo.chamfer

# Cursor (~/.cursor/mcp.json) or VS Code (.vscode/mcp.json in the workspace)
chamfer setup mcp --client cursor --project C:\work\MyVideo.chamfer
chamfer setup mcp --client vscode --project C:\work\MyVideo.chamfer
```

| Client | Config file | Section | Entry |
|---|---|---|---|
| `claude` | `%APPDATA%\Claude\claude_desktop_config.json` (macOS: `~/Library/Application Support/Claude/...`, Linux: `~/.config/Claude/...`) | `mcpServers` | `command` + `args` |
| `cursor` | `~/.cursor/mcp.json` | `mcpServers` | `command` + `args` |
| `vscode` | `.vscode/mcp.json` in the current folder | `servers` | `type: "stdio"`, `command` + `args` |

Defaults and flags:

- `--print` writes nothing; stdout is the complete client config JSON.
- `--config-file PATH` overrides the target config path.
- `--project PATH` defaults to `./MyVideo.chamfer`; the server starts with
  `--mcp-stdio --project <path> --create`, plus `--name`, `--width` (1080),
  `--height` (1920), and `--fps` (30).
- `--server PATH` overrides the `chamferd` executable; by default it is looked
  up next to `chamfer`, its parent, or `%LOCALAPPDATA%\Chamfer`.
- `--actor NAME` (default `agent`), `--mode read_only|suggest|edit|autopilot`
  (default `edit`), `--token TOKEN` (default `dev-token`; change it), and
  repeatable `--allowlist DIR` (default: the project folder) build the actor
  spec passed to `chamferd`.
- Writing merges only the `chamfer` entry: other servers and top-level keys
  are preserved. An existing file that is not valid JSON or has a non-object
  section is left untouched and reported as an error.
- Restart the client after writing; `--json` prints a report with
  `config_path`, `section`, `entry`, `created`, and `replaced`.

Check the environment any time with `chamfer doctor` (FFmpeg, whisper, MCP
daemon, environment overrides). `--json` is available for scripting; the
command exits non-zero when a required check (currently FFmpeg) fails.

## CLI agent onboarding: `chamfer setup agent`

For local coding agents (Claude Code, Codex, Gemini/Antigravity, OpenCode) and
the JSON-config clients, `chamfer setup agent` detects the client, reports
whether it is installed, its `--version` line, and whether credentials look
present (vendor environment variables or known sign-in files; file contents
are never read), and prints or merges only the `chamfer` MCP entry.

```powershell
# Print-only report: detection, config entry, connect prompt, skill path
chamfer setup agent --client claude-code --project C:\work\MyVideo.chamfer

# Print just the JSON config (or TOML/JSON snippet for codex/opencode)
chamfer setup agent --client claude-code --print --project C:\work\MyVideo.chamfer

# Merge the chamfer entry into an existing JSON config
chamfer setup agent --client cursor --write --project C:\work\MyVideo.chamfer
chamfer setup agent --client claude-code --write --config-file C:\work\claude.json --project C:\work\MyVideo.chamfer
chamfer --json setup agent --client gemini --project C:\work\MyVideo.chamfer
```

| Client | `--write` behaviour | Default config path |
|---|---|---|
| `claude-code` | merges the `chamfer` entry | `~/.claude.json` |
| `gemini` | merges the `chamfer` entry | `~/.gemini/settings.json` |
| `cursor` | merges the `chamfer` entry | `~/.cursor/mcp.json` |
| `vscode` | merges the `chamfer` entry | `.vscode/mcp.json` in the current folder |
| `claude-desktop` | merges the `chamfer` entry | `%APPDATA%\Claude\claude_desktop_config.json` (platform paths on macOS/Linux) |
| `codex` | print-only TOML snippet | none |
| `opencode` | print-only JSON snippet | none |

- **The default is print-only.** Nothing is written unless `--write` is passed.
- `--write` merges only `chamfer`; other servers and top-level keys stay. A
  malformed JSON file or a non-object section is refused and left untouched.
- `codex` and `opencode` use non-`mcpServers` formats, so `--write` reports
  `snippet_only` and never writes; copy the printed snippet by hand.
- `--print` prints the config JSON for JSON clients and the snippet for
  `codex`/`opencode`.
- Detection uses `PATH` (or `--bin-dir DIR`); missing clients never block
  setup. `--server`, `--name`, `--width`, `--height`, `--fps`, `--actor`,
  `--mode`, `--token`, and `--allowlist` behave as for `setup mcp`.
- Chamfer is always the MCP server started by the client. Chamfer never passes
  permissive agent flags such as `--allow-all-tools` or
  `--dangerously-skip-permissions`; the actor mode and allowlist apply.
- The report includes a paste-ready `connect_prompt` and the built-in skill
  path (`docs/skills/README.md`).

## Stdio setup (recommended for desktop MCP clients)

The MCP server runs as a child process reading newline-delimited JSON-RPC 2.0
on stdin and writing responses on stdout. `--mcp-stdio` requires `--project`
and one actor.

```powershell
chamferd.exe --mcp-stdio ^
  --project C:\work\MyVideo.chamfer ^
  --create --name "My Video" --width 1080 --height 1920 --fps 30 ^
  --actor "my-agent:edit:dev-token:C:/work"
```

Typical MCP client configuration (use your own paths and token; note JSON
requires escaping backslashes in Windows paths):

```json
{
  "mcpServers": {
    "chamfer": {
      "command": "C:\\Users\\you\\AppData\\Local\\Chamfer\\chamferd.exe",
      "args": [
        "--mcp-stdio",
        "--project",
        "C:\\work\\MyVideo.chamfer",
        "--create",
        "--name",
        "My Video",
        "--width",
        "1080",
        "--height",
        "1920",
        "--fps",
        "30",
        "--actor",
        "my-agent:edit:dev-token:C:/work"
      ]
    }
  }
}
```

- `--create` creates the bundle if it does not exist yet; omit it to require
  an existing project.
- Keep `--project`, the allowlist folder, and your media on local disk.
- For `suggest` mode, writes return proposals with a confirmation token instead
  of applying; the human approves in the UI or with the token.
- The first `--actor` is used for stdio. Actor specs are
  `name:mode:token[:allowlist1;allowlist2]` where the allowlist uses `;` between
  folders. Example with two folders:
  `"agent:edit:secret:C:/work;D:/rushes"`.

### Actor permission modes

| Mode | What it can do |
|---|---|
| `read_only` | Read/inspect tools only (project, timeline, media, analysis, render inspection, `qc_report`, history, presence) |
| `suggest` | Read + preview plus `op_apply`/`recipe_run` as proposals for human approval; other writes are rejected |
| `edit` | Normal editing: reads, previews, validated writes, renders, undo |
| `autopilot` | Like `edit`; intended for trusted unattended agents |

Additional limits apply through scopes, per-track/sequence restrictions,
folder allowlists, batch size limits, destructive-op confirmation, and the
admin kill switch. Every call is written to `<bundle>/logs/audit.jsonl`.

## HTTP server setup (multi-client / live co-editing)

Start `chamferd` without `--mcp-stdio` to run the loopback HTTP + WebSocket
server:

```powershell
chamferd.exe --project C:\work\MyVideo.chamfer --create ^
  --bind 127.0.0.1 --port 8787 ^
  --actor "editor:edit:dev-token:C:/work" ^
  --actor "agent:edit:agent-secret:C:/work"
```

It prints `chamferd listening on http://127.0.0.1:8787` (use `--port 0` to
pick a free port). Clients authenticate with
`Authorization: Bearer <actor-token>`.

| Route | Purpose |
|---|---|
| `GET /health` | Liveness |
| `GET /v1/projects` | List open project sessions |
| `POST /v1/projects/open` | Open/create a project session |
| `POST /v1/projects/{project}/tools/batch` | Run a sequential, non-atomic batch of tool calls |
| `POST /v1/projects/{project}/tools/{tool}` | Call one tool |
| `POST /v1/projects/{project}/mcp` | MCP JSON-RPC over streamable HTTP |
| `GET /v1/projects/{project}/ws` | WebSocket events / presence |
| `GET /v1/admin/actors` | List actors and modes |
| `POST /v1/admin/revoke` | Kill switch: revoke an actor |

The same actor token can be shared between the human editor and agent, or
given to each separately with different modes.

## MCP protocol surface

- `initialize` returns server info (`chamfer`, version) and protocol
  `2024-11-05`, plus `tools`, `resources`, and `prompts` capabilities.
- `ping`, `tools/list`, `tools/call`, and `tools/batch` are supported.
- `resources/list` exposes `chamfer://project/summary`,
  `chamfer://project/timeline`, and `chamfer://project/capabilities`.
- `prompts/list` exposes one prompt per built-in recipe (9 recipes) with an
  optional `options` argument.

Tool results are JSON envelopes in `result.content[0].text`. Writes return
receipts; check `data.verified == true` (or `result.verified`) before treating
an edit as committed. `render_frame` / `render_contact_sheet` also return
cached artifact paths inside the bundle.

### Batched tool calls

MCP method `tools/batch` (params are the batch request), HTTP
`POST /v1/projects/{project}/tools/batch`, and CLI
`chamfer tool batch <BUNDLE> --file FILE` (`-` reads stdin) all call the same
sequential batch runner. A request looks like:

```json
{
  "stop_on_error": true,
  "calls": [
    {"tool": "project_summary", "arguments": {}},
    {"tool": "capabilities", "arguments": {}}
  ]
}
```

- `calls` is required, non-empty, and limited to 100 entries. Each entry
  needs a non-empty `tool`; `arguments` is optional and defaults to `{}`.
  `stop_on_error` defaults to `true`. The request is validated before any
  call runs; malformed requests return HTTP 400 `invalid_request`, MCP
  JSON-RPC `-32602`, or a CLI usage error, with zero calls executed.
- Calls run in order through `call_tool`, so each call enforces its own actor
  mode, scopes, allowlist, lock preflight, receipt, and one audit row.
  Successful calls commit their own revisions immediately. A batch is **not**
  an atomic `OpBatch`: a later failure or skipped call never rolls back an
  earlier call. For all-or-nothing timeline edits, use one `op_apply` batch.
- Results are `{index, tool, ok: true, revision, data}` for success,
  `{index, tool, ok: false, revision, error}` for failure, and
  `{index, tool, ok: false, skipped: true, reason: "stopped_after_error", revision}`
  for calls not attempted after a failure. The envelope is
  `{ok, tool: "batch", count, executed, succeeded, failed, skipped, stop_on_error, revision, results}`
  with `ok = failed == 0 && skipped == 0`.
- Per-call failures are data: HTTP returns 200 with `ok: false`, MCP returns
  a tool result whose `isError` mirrors `ok` (with the envelope JSON in
  `content[0].text`), and the CLI prints the envelope and exits 1 when `ok`
  is false. The batch is a transport entry point, not a new tool; the tool
  catalog remains 55 (ADR-023 in [DECISIONS.md](../DECISIONS.md)).

## Tools (55)

Every MCP tool descriptor has a short `title` and standard MCP `annotations`
(`readOnlyHint`, `destructiveHint`, `openWorldHint`), so clients can show and
guard tools before calling them. `chamfer tool list [--mode MODE]` shows each
tool's title, class, hints, and whether an actor in that mode is `enabled`,
with a human `reason` when it is not (for example "mode read_only rejects
write tools"). No tool can change an actor's mode, allowlist, or integration
settings; those stay in operator configuration and CLI setup.

| Group | Tools |
|---|---|
| Read/inspect | `capabilities`, `project_summary`, `project_inspect`, `timeline_get`, `clip_get`, `media_list`, `media_probe`, `transcript_get`, `scenes_get`, `beats_get`, `history_list`, `presence_get` |
| Inspect media | `render_frame`, `render_contact_sheet`, `qc_report` |
| Edit | `op_preview`, `op_apply`, `undo` |
| Media management | `media_import`, `media_relink` |
| Analysis | `analysis_start`, `analysis_status`, `analysis_cancel` |
| Short-form | `captions_export`, `captions_import`, `loudness_get`, `render_start`, `render_variants`, `job_status`, `job_cancel` |
| Recipes | `recipe_run` |
| Branches | `branch_create`, `branch_list`, `branch_get`, `branch_apply`, `branch_diff`, `branch_merge`, `branch_discard`, `branch_render` |
| Locks | `lock_acquire`, `lock_renew`, `lock_release`, `lock_list` |
| Keyframes and grading | `keyframe_curve_get`, `keyframe_set`, `scopes_get` |
| LUTs | `lut_list`, `lut_register`, `lut_delete` |
| Plugins and skills | `plugin_list`, `skill_export`, `skill_list` |
| Visual search and tracking | `visual_index`, `visual_search`, `subject_track` |

See [branches.md](branches.md), [locks.md](locks.md), [keyframe-curves.md](keyframe-curves.md),
[color-grading.md](color-grading.md), [plugin-sdk.md](plugin-sdk.md), and
[visual-search.md](visual-search.md) for the M6 tools.

## Recommended agent loop

1. **Orient** — call `capabilities`, `project_summary`, and `timeline_get`.
2. **Import/relink** — `media_import` (files, `paths`, or a `folder`) or
   `media_relink` for offline assets. Both respect the actor allowlist; see
   [relink.md](relink.md).
3. **Preview before editing** — `op_preview` with `base_revision` and `ops`
   shows the projected diff, warnings, and estimated dirty frames. Writes use
   `op_apply` with the current `base_revision`; a stale revision is rejected
   with structured conflict details.
4. **Apply an atomic batch** — `op_apply` returns a receipt. Batch ops apply
   completely or not at all; undo is the same command bus (`undo`). When
   multiple agents edit concurrently, acquire leases first (`lock_acquire`,
   `lock_renew`, `lock_release`, `lock_list`); a batch touching a resource
   leased by another owner is rejected with `locked` (HTTP 409). To explore
   risky edits off the main line, use `branch_create` / `branch_apply` and let
   a human or agent `branch_merge` or `branch_discard`; see
   [locks.md](locks.md) and [branches.md](branches.md).
5. **Inspect** — `render_frame` at a timeline time or a contact sheet, then
   `qc_report` when approaching delivery. `scopes_get` reports histogram,
   waveform, and vectorscope data for grading; `keyframe_curve_get` previews
   keyframe curves.
6. **Render** — `render_start` queues a durable job; poll `job_status` or
   cancel with `job_cancel`. `render_variants` exports multiple aspect ratios.
7. **Verify** — confirm receipts are verified and inspect QC findings before
   reporting completion.

Example `tools/call` payloads:

```json
{"name": "media_import", "arguments": {"paths": ["C:/work/clip.mp4"], "intent": "import source"}}
{"name": "op_apply", "arguments": {"base_revision": 1, "ops": [{"type": "add_clip", "...": "..."}], "intent": "place clip"}}
{"name": "recipe_run", "arguments": {"recipe": "caption", "options": {"style": "karaoke", "words_per_caption": 4}}}
{"name": "render_start", "arguments": {"output": "C:/work/out.mp4", "crf": 20}}
```

The desktop command palette's **Copy MCP** button produces exactly this
JSON-RPC `tools/call` request for the action that ran, and **Copy CLI** gives
the matching `chamfer tool call` command; see
[command-palette.md](command-palette.md).

The complete working example is the M2 gate demo:
`scripts/demo-m2.ps1` and [demos/m2-gate.md](demos/m2-gate.md). The short-form
recipe workflow is in [shortform-workflows.md](shortform-workflows.md) and
[skills/README.md](skills/README.md).

## Permissions and audit troubleshooting

- `forbidden`: mode/scope/track/allowlist rejected the call. Check the actor
  spec and `capabilities`; use an allowlisted folder or a different actor mode.
- `killed`: the actor was revoked through the admin kill switch.
- `locked`: another owner holds an active lease on the project, timeline, track, or clip. Wait for expiry, `lock_release` your own lease, or coordinate with the owner (see [locks.md](locks.md)).
- `no_hardware` / render errors: see [troubleshooting.md](troubleshooting.md).
- Every tool call, actor, revision, and outcome is recorded in
  `<bundle>/logs/audit.jsonl`.
