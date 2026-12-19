# `beat-sync`

Use the stored beat grid to split or align video cuts to beats.

## Options

| Option | Default | Meaning |
|---|---|---|
| `asset_id` | clip's asset | Asset with stored `beats` analysis |
| `clip_id` | first V1 clip | Clip to split |
| `max_splits` | `8` | Maximum number of beat splits |
| `min_gap_ms` | internal | Minimum spacing between cuts |

## What it does

1. Loads stored `beats` (`analysis_start` kind `beats`). Real audio uses
   spectral-flux/autocorrelation detection; fixture payloads can provide
   `bpm` or `beats_ticks`.
2. Picks beats that fall inside the clip and splits the clip at those points.
3. Returns a warning when no beats overlap the clip.

## Notes

- Use `beats_get` / `analysis_status` to inspect `bpm`, beat ticks, and
  downbeats before cutting.
- Run `music-duck` or `shortform` after beat-sync to add the music bed.
