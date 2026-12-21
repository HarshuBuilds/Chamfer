# Review workflow: notes, rules, references, locks

Project schema v3 keeps creator context in the project document, so it is
validated, undoable, and visible to every client through the same tools
(ADR-026). Nothing is stored in side files, and no media is copied or uploaded.

## One-call inspect

Use the `project_inspect` tool to read the whole context in one call:

```powershell
chamfer --json tool call Show.chamfer project_inspect --args '{}'
```

It returns the project id/name/schema version, `brand_kit`, `review_notes`
(open list, open count, resolved count), `future_rules`, `taste` (summary and
references), `regen_locked_clips`, `duration_ticks`, `revision`, and a `brief`
that already includes the open notes and active rules.

## Notes and future-build rules

Notes attach to a time point and/or a clip. Rules carry into the next build.

```json
{
  "base_revision": 4,
  "ops": [
    {
      "type": "add_review_note",
      "note": {
        "id": "note-1",
        "author": "reviewer",
        "text": "Trim the pause before the hook",
        "at": "0.5s",
        "clip_id": "clip-1"
      }
    },
    {
      "type": "add_future_rule",
      "rule": { "id": "rule-1", "text": "Always start with the result", "active": true }
    }
  ],
  "intent": "record review feedback"
}
```

- `resolve_review_note` takes `note_id` and an optional `resolution` text;
  `remove_review_note` deletes the note.
- `remove_future_rule` takes `rule_id`. Set a rule inactive only by removing
  and re-adding it with `active: false` if you want to keep history in notes.
- `project_inspect.brief` lists every open note and active rule under
  "Open review notes" and "Rules for future builds", so an agent receives the
  feedback in one call instead of a separate lookup.
- When the project has no stored transcript, the `shortform` and `caption`
  recipes combine the `brief` (or `text`/`transcript_text`) option with the
  open notes and active rules before building caption words.

## Brand kit

```json
{
  "base_revision": 4,
  "ops": [
    {
      "type": "set_brand_kit",
      "kit": {
        "name": "Studio",
        "palette": ["#f5a623", "#101010", "#ffffff"],
        "display_font": "Montserrat",
        "body_font": "Inter",
        "caption_style": "bold",
        "logo_path": "C:/work/brand/logo.png",
        "tone": "Direct, friendly",
        "params": { "color": "#ffffff", "highlight_bg": "#f5a623" }
      }
    }
  ],
  "intent": "set brand kit"
}
```

- Colours must be 3- or 6-digit hex values with `#`. Font and logo paths are
  references only; Chamfer does not copy or upload them.
- `clear_brand_kit` removes the kit.
- The `directing` recipe applies `caption_style` and recognised style keys in
  `params` to captions it creates; see
  [shortform-directing.md](shortform-directing.md).

## References and taste summary

The taste profile v0 stores references (local path or URL plus metadata),
1-5 ratings, and one written summary.

```json
{
  "base_revision": 4,
  "ops": [
    {
      "type": "add_reference",
      "reference": {
        "id": "ref-1",
        "title": "Fast-cut explainer",
        "source": "https://example.test/watch?v=1",
        "kind": "url",
        "tags": ["pacing", "hook"],
        "rating": 4,
        "summary": "Strong first line, cuts on every verb",
        "metadata": { "duration_seconds": 42.5 }
      }
    },
    { "type": "set_taste_summary", "summary": "Fast hooks, plain captions, warm light." }
  ],
  "intent": "add reference"
}
```

- `rate_reference` takes `reference_id`, optional `rating` (1-5 or `null` to
  clear), and optional `summary`. `remove_reference` deletes the item.
- Sources are text. Chamfer never downloads media for a reference and never
  copies files into the bundle.
- Optional opt-in fetch: `chamfer reference fetch <BUNDLE> <URL> --yes` runs
  one explicit external `yt-dlp --dump-single-json --no-playlist
  --skip-download` call with a hard timeout (`--timeout-secs`, default 30) and
  a 2 MiB output cap, then stores only safe metadata (title, uploader,
  channel, duration, size, extractor) through `add_reference`. Without
  `--yes` it refuses. If `yt-dlp` is missing it fails cleanly and leaves the
  project unchanged. There is no background network use. `yt-dlp` is an
  optional external tool and is not bundled.

## Regeneration lock

Set `regen_locked` on a clip to keep automatic recipes (vertical reframe,
beat sync, shortform transforms, `directing`) from changing it:

```json
{
  "base_revision": 6,
  "ops": [{ "type": "set_clip_regen_lock", "clip_id": "clip-2", "locked": true }],
  "intent": "protect approved clip"
}
```

Locked clips are listed in `project_inspect.regen_locked_clips`; recipes that
skip them return a warning that names the clip.

## Review loop checklist

1. Run the agent or recipe with `brief` text; open notes and active rules are
   included automatically.
2. Read `project_inspect` before approving; resolve notes as they are handled
   (`resolve_review_note` with a short resolution).
3. Rate references that shaped the cut so the taste summary stays useful.
4. Lock approved clips, then export. Use `undo` if a batch took the wrong
   direction; every op above has an inverse.
