# `rough-cut`

Assemble a rough cut from a list of clips.

## Options

| Option | Default | Meaning |
|---|---|---|
| `clips` | none | Array of `{asset_id, start, duration, source_start}` (or asset keys) |
| `track_id` | `V1` | Target video track |
| `clear` | `false` | Remove existing clips before adding |

## What it does

- Resolves each clip's asset, appends it end to end on the target track, and
  allocates conflict-free clip ids.
- Applies all adds as one undoable batch through the op bus.
- Returns a warning or no-op summary when the list is empty.

## Notes

- Source ranges are validated against the asset duration when known.
- Pair with `silence-cut`, `filler-cut`, `caption`, and `shortform` for a full
  short-form pass.
