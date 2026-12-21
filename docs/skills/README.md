# Built-in Skills (Recipes)

Recipes are deterministic plans of typed ops. `recipe_run` previews/applies
them through the same op bus as manual edits, so every batch is undoable and
returns a verified receipt. Each recipe accepts an `options` object.

## How to run a skill

Skills are exposed over MCP as prompts, through the `recipe_run` tool, and
through the CLI (`chamfer recipe list`, `chamfer recipe run <BUNDLE> <name> [--options JSON]`).
Discover tools and schemas with `chamfer tool list` / `chamfer tool schema <name>`
and call any tool with `chamfer tool call`; every path runs the same op bus:

```json
{
  "name": "recipe_run",
  "arguments": {
    "recipe": "caption",
    "options": { "style": "karaoke", "words_per_caption": 4 }
  }
}
```

- In `edit`/`autopilot` modes the recipe applies as atomic batch(es) and
  returns verified receipts (each batch is undoable with `undo`).
- In `suggest` mode the result is a proposal (projected diff and confirmation
  token) instead of an applied edit, so a human can approve it.
- `force: true` overrides a confirmation requirement where applicable.
- Inspect the plan first with `capabilities` / `prompt_descriptors` (MCP
  `prompts/list`) and read [shortform-workflows.md](../shortform-workflows.md)
  for end-to-end options and examples.

For example, the `shortform` recipe takes rushes, a brief, and music and
produces a captioned vertical cut plus variants; the M4 gate demo in
[../demos/m4-gate.md](../demos/m4-gate.md) is a complete worked run.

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
| `directing` | [shortform-directing.md](shortform-directing.md) | Apply the layered-paper camera, mood, and text presets |
| `cover` | [shortform-directing.md](shortform-directing.md) | Export a deterministic cover still with optional text |

## Workflow skill docs

- [shortform-directing.md](shortform-directing.md) - pacing profiles and cut
  receipts (`filler-cut`), the `layered-paper` directing pilot (`directing`),
  cover stills (`cover`), and clip regeneration locks.
- [review-workflow.md](review-workflow.md) - brand kit, review notes,
  future-build rules, references and taste summary, and regen locks through
  `project_inspect`, `op_apply`, and the opt-in `reference fetch` command.

## Sharing skills as packages (M6-08)

Built-in recipes can be exported and listed as portable skill packages
(`skill/skill.json` with a prompt, tags, and a validated list of built-in
recipe names) through the `skill_export` and `skill_list` tools. Packages live
under `<bundle>/skills` and can be zipped or shared as folders. Effect plugins
are declarative manifests loaded from `<bundle>/plugins` and `./plugins`; see
[plugin-sdk.md](../plugin-sdk.md) for the manifest schema and the `plugin_list`
tool.

Shared conventions:

- Times accept ticks (`*_ticks`) or human values (`"1.5s"`, `"00:00:01.500"`,
  frame numbers depending on the argument).
- `summary` and `warnings` are returned in the result. Empty plans return a
  no-op summary instead of failing.
- See [docs/shortform-workflows.md](../shortform-workflows.md) for the full
  workflow guide and tool reference.
