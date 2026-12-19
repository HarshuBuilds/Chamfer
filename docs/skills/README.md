# Built-in Skills (Recipes)

Recipes are deterministic plans of typed ops. `recipe_run` previews/applies
them through the same op bus as manual edits, so every batch is undoable and
returns a verified receipt. Each recipe accepts an `options` object.

| Recipe | Doc | What it does |
|---|---|---|
| `rough-cut` | [rough-cut.md](rough-cut.md) | Assemble clips from a manifest |
| `silence-cut` | [silence-cut.md](silence-cut.md) | Remove silent ranges from a clip |
| `caption` | [caption.md](caption.md) | Add captions from transcript/text |
| `vertical-reframe` | [vertical-reframe.md](vertical-reframe.md) | Cover-crop to vertical with keyframes |
| `beat-sync` | [beat-sync.md](beat-sync.md) | Split/align cuts to a beat grid |
| `music-duck` | [music-duck.md](music-duck.md) | Add music with sidechain ducking |
| `qc-deliver` | [qc-deliver.md](qc-deliver.md) | Run QC and queue a normalized export |
| `filler-cut` | [filler-cut.md](filler-cut.md) | Cut "um"/"uh" filler words |
| `shortform` | [shortform.md](shortform.md) | Rushes + brief + music -> vertical + variants |

Shared conventions:

- Times accept ticks (`*_ticks`) or human values (`"1.5s"`, `"00:00:01.500"`,
  frame numbers depending on the argument).
- `summary` and `warnings` are returned in the result. Empty plans return a
  no-op summary instead of failing.
- See [docs/shortform-workflows.md](../shortform-workflows.md) for the full
  workflow guide and tool reference.
