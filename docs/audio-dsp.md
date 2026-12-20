# Audio DSP depth (M6-05)

New audio effects in `chamfer-audio::dsp`, wired into `parse_audio_effect`,
`apply_clip_effects`, and the offline `mix_with_decoder` / `mix_sequence` path.
All processors run at 48 kHz stereo-linked float PCM and are deterministic.

| Kind | Params | Behaviour |
|---|---|---|
| `audio.eq` | `mode` (`peak`/`peaking`/`bell`, `lowpass`/`lp`, `highpass`/`hp`, `lowshelf`, `highshelf`), `frequency` (Hz), `gain_db`, `q` | RBJ biquad band with transposed direct form II state. |
| `audio.compressor` | `threshold_db`, `ratio` (>= 1), `attack_ms`, `release_ms`, `makeup_db`, `knee_db` | Peak-linked feed-forward compressor with soft knee. |
| `audio.noise_reduction` / `audio.gate` | `threshold_db`, `floor_db` (or `reduction_db`), `attack_ms`, `release_ms` | Downward expander: peaks below threshold fade to `floor_db`; above threshold unity gain. |
| `audio.duck` (enriched) | existing `threshold_db`, `duck_db`, `attack_ms`, `release_ms` + new `lookahead_ms` (0..500) and `highpass_hz` (0..8000) | Sidechain bus is high-passed when `highpass_hz > 0`; `lookahead_ms` holds sidechain peaks so ducking starts before dialogue. |

Clip effects accept all four kinds; track effects accept everything except
`audio.fades` (unchanged rule). `chamfer-ui` exposes defaults for these kinds
and `capabilities` lists them.

Tests: `cargo test -p chamfer-audio --test m6_dsp` covers peaking boost,
lowpass attenuation, compressor level reduction, noise-reduction gating with
loud-signal unity gain, ducking lookahead before voice onset, and sidechain
highpass ignoring low-frequency rumble.
