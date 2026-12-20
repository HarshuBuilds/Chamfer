# Missing / offline media and relink (M5-04)

Chamfer stores asset paths as strings; media stays on disk. Moving or renaming
media files never mutates or corrupts the project bundle: clips keep their
asset references, the project reopens, and offline assets are reported clearly
until they are relinked.

## Detection

- Media panel shows a `MISSING` badge per offline asset and a `N offline`
  banner with a **Folder with moved media** + **Relink all** control.
- `media_list` returns `exists: false` for each offline asset.
- `media_relink` with no arguments returns the structured `missing` list
  (`asset_id`, `name`, `path`, `resolved_path`).
- QC reports a `missing_media` / `missing_asset` finding (`metrics.missing_media`).
- Preview and export fail with a typed `RenderError::MissingMedia` error
  (`media file for asset '…' is offline: …`) before any temp file or encoder is
  created; an existing good export is never replaced by a failed one.

## Relinking

All relinks go through the typed `Op::RelinkAsset { asset_id, path }` command
and are atomic, attributed, undoable, and persisted in the bundle history.

### Desktop UI

- Per-asset: paste a new path in the media bin and click **Relink**. The path
  must resolve to an existing file (relative paths resolve against the bundle
  directory); invalid paths leave the document and selection unchanged and show
  an error.
- Batch: choose a folder containing the moved media and click **Relink all**.
  Every offline asset is matched by file name (case-insensitive, preferring an
  exact-case match when unique). Unique matches are applied in **one atomic
  `OpBatch`**, so one undo restores every path. Ambiguous or missing matches are
  left offline and reported in the status message.

### Headless / agent tool: `media_relink`

```json
{"asset_id": "asset-1", "path": "D:\\moved\\clip.mp4"}
{"folder": "D:\\moved", "recursive": true, "dry_run": true}
{"asset_ids": ["asset-1", "asset-2"], "folder": "D:\\moved", "intent": "relink after move"}
{}
```

- `asset_id` + `path`: validate the file exists and its extension fits the
  asset kind, then apply one `RelinkAsset` op.
- `folder` (+ optional `recursive`, `asset_ids`): scan up to 20,000 files
  (depth 16) for matching file names and apply all unique matches in one batch.
  The response lists `resolved`, `unresolved` (with candidate paths for
  ambiguous names), `missing`, `receipt`, and `verified`.
- `dry_run: true`: return the same plan without applying or bumping revision.
- No arguments: return the current `missing` list.
- Relative paths are checked against the actor folder allowlist, same as
  `media_import`.

## Renderer cache invalidation

`FrameRenderer` keys cached probes, decoded frames, and sequential decoder
streams by asset id **and resolved path**, so relinking an asset invalidates
stale frames and restarts decoding immediately in the same renderer instance
(preview and export).

## Files

- `crates/chamfer-agent/src/relink.rs`: missing-asset detection, bounded folder
  scan, deterministic filename matching, and op building.
- `crates/chamfer-agent/src/tools.rs` / `mcp.rs` / `permissions.rs`:
  `media_relink` tool (part of the 54-tool surface, class `Media`).
- `crates/chamfer-render/src/render.rs`, `error.rs`, `export.rs`: path-keyed
  caches, `RenderError::MissingMedia`, export preflight.
- `crates/chamfer-ui/src/state.rs`, `backend.rs`, `panels.rs`: validated relink
  and folder batch UX.

## Tests

- `cargo test -p chamfer-agent --test m5_relink` — offline move, reopen intact,
  clear render error, invalid path rejection, dry-run, atomic folder relink,
  undo, render success, persistence, relink back, explicit single relink.
- `cargo test -p chamfer-agent relink::tests` — folder matching, ambiguity,
  recursive/non-recursive scans, relative-path resolution.
- `cargo test -p chamfer-ui --test m3_core relink` — UI validation, folder batch
  undo/relink, persisted reopen.
- `cargo test -p chamfer-render --test render export_reports_offline` — export
  preflight leaves no output or temp files.
