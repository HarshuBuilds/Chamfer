# `filler-cut`

Remove filler words from a clip into one undoable batch.

## Options

| Option | Default | Meaning |
|---|---|---|
| `clip_id` | first clip on V1 | Target video clip |
| `text` / `transcript_text` | none | Fallback transcript when the index has none |

Filler list: `um`, `uh`, `erm`, `ah`, `hmm`, `mm`, `like`, `basically`,
`literally` (case and punctuation ignored).

## What it does

1. Loads the stored transcript for the clip's asset, or uses `text` and stores
   a timed-word transcript.
2. Finds filler word ranges with a small padding around each word, clipped to
   the clip's source range.
3. Splits the clip into the kept segments: the original clip is trimmed to the
   first kept segment and new clips are added for the rest, laid end to end on
   the timeline.
4. Returns a no-op summary if no filler words are found, and an error if the
   cut would remove the whole clip.

## Notes

- Keyframes on the original clip are not copied to the split-off clips; run
  `vertical-reframe` after `filler-cut` to keep crop keyframes consistent.
- The whole split/trim batch undoes as one step.
