# `silence-cut`

Remove silent ranges from a clip and close the gaps.

## Options

| Option | Default | Meaning |
|---|---|---|
| `clip_id` | first clip on V1 | Target video/audio clip |
| `min_silence_ms` | `350` | Minimum silent gap to cut |
| `padding_ms` | `100` | Audio kept around speech |
| `threshold_db` | `-38` | VAD threshold when analyzing audio |
| `asset_id` | clip's asset | Asset with stored `silence` analysis |

## What it does

1. Reads stored `silence` ranges (`analysis_start` kind `silence`). Real audio
   uses energy VAD with optional padding; silence at clip start or end is
   handled as an edge gap.
2. Keeps the non-silent segments, trimming the original clip and adding clips
   for the remaining kept parts on the same track.
3. Returns a no-op when no silent ranges overlap the clip.

## Notes

- If no `silence` analysis exists, run `analysis_start` first.
- One undo restores the original clip.
