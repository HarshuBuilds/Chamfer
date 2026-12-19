# `music-duck`

Add a music bed under dialogue on a separate audio track and duck it while
dialogue is present.

## Options

| Option | Default | Meaning |
|---|---|---|
| `asset_id` / `audio_asset_id` | first audio asset | Music source |
| `duck_db` / `gain_db` | `-9` (legacy `gain_db`) | Reduction while sidechain is hot |
| `threshold_db` | `-30` | Sidechain threshold |
| `attack_ms` / `release_ms` | `40` / `250` | Envelope times |
| `fade_in` / `fade_out` | `0.25s` | Music fades in seconds |
| `music_gain_db` | `0` | Base music gain |
| `duration` | music/sequence length | Clip length |
| `track_id` | next free `A#` | Music track |

## What it does

- Adds a new audio track (`Op::AddTrack`) if no free audio track exists.
- Adds the music clip.
- Adds `audio.duck` (sidechain from all other non-ducked audio buses) and
  `audio.fades` effects on the music clip.
- Returns the duck params in the result for inspection.

## Notes

- `audio.duck` acts per bus: any other audio bus above the threshold triggers
  ducking. Keep voice on a separate track from music.
- `loudness_get` reports per-bus LUFS so you can check voice vs music balance.
- Export with `target_lufs`/`true_peak_db` to normalize and limit the mix.
