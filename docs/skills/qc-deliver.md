# `qc-deliver`

Run QC on the current timeline and optionally queue a loudness-normalized
export.

## Options

| Option | Default | Meaning |
|---|---|---|
| `output` | none | Export path; when set, queues a render |
| `crf` | render default | H.264 quality |
| `preset`, `chunk_frames` | - | Passed to the render job |
| `start` / `end` | full sequence | Export range |
| `target_lufs` | none | Loudness target (e.g. `-14` social, `-16` podcast) |
| `true_peak_db` | `-1` | True-peak ceiling |

## What it does

- Builds a QC report from the project: timeline summary, caption checks,
  loudness/true-peak state, and warnings.
- When `output` is set, queues a render job with normalization settings and
  returns both the QC result and job info.
- The render result reports `integrated_lufs`, `true_peak_db`,
  `loudness_before_lufs`, and `loudness_gain_db` so delivery levels can be
  verified from the job result.

## Notes

- `loudness_get` gives a dry-run view before rendering: mix LUFS, per-bus
  levels, gain to target, projected true peak, and whether the target is
  reachable under the ceiling.
- Platform targets: Shorts/Reels/TikTok about `-14 LUFS`, YouTube about
  `-14 LUFS`, podcasts about `-16 LUFS`; true peak `-1 dBTP`.
