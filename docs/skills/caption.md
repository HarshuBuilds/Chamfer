# `caption`

Add caption cues to the timeline from a stored transcript or text hint.

## Options

| Option | Default | Meaning |
|---|---|---|
| `asset_id` | clip's asset | Asset whose transcript is used |
| `text` / `transcript_text` / `brief` | none | Fallback text |
| `style` | `clean` | Preset or style object (`clean`, `bold`, `outline`, `shadow`, `karaoke`) |
| `words_per_caption` | `5` | Words per cue |
| `start` / `end` | full duration | Optional range |

Cues are created from transcript word timings in chunks of
`words_per_caption`. Cue text joins the words, with exact tick start/end from
the first/last word.

## Related tools

- `captions_import` imports SRT/VTT from `content` or `path`, optionally
  replaces existing captions, applies a style, and warns on fast reading speed
  (> 25 chars/s or > 42 chars per cue).
- `captions_export` exports `srt` or `vtt` and returns the text plus warnings.

## Notes

- Captions render through the shared evaluator, so preview and export match.
- `karaoke` highlights words using the transcript timing stored in the caption
  style.
