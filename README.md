# Chamfer

**A local-first, multiplayer editing engine where humans and agents share the same timeline, the same typed operations, and the same undo history.**

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache-2.0-blue.svg)](LICENSE)
[![Windows](https://img.shields.io/badge/Windows-Ready-blue)](https://www.microsoft.com/en-us/windows)
[![Rust](https://img.shields.io/badge/Rust-1.75+-orange.svg)](https://www.rust-lang.org/)

---

## One-liner

A video editor built around the idea: **an agent should be able to work like an editor, not like a chatbot that produces a finished file.**

## Status

**Planning → Foundation** - Solo project, actively planning the engine architecture and v1 scope.

## Vision

Today, an agent that wants to edit video has three bad options:

1. **Drive a closed NLE through a scripting bridge** - Powerful, but proprietary, brittle, and not designed for agents.
2. **Generate a video from a prompt or JSON spec** - Fast, but not editing. No timeline, no review, no human collaboration.
3. **Use a thin web editor with MCP tools** - Great demo, but shallow editing depth, single-writer assumptions.

**The bet:** The winning tool is an editing environment designed for multiple editors — human and machine — from the protocol up. The moat is a stable, typed editing protocol, verified edits, live multi-editor collaboration, a deterministic render pipeline, and short-form workflow depth.

## Quick Stats

| Metric | Target |
|---|---|
| Time to first exported cut (new user) | < 20 min |
| Agent north-star task success | > 80% without human repair |
| 1080p30 playback, 2 video tracks | Smooth on mid-range GPU |
| Export speed | ≥ 1× realtime with hardware encoder |
| Project open, 100 clips | < 2 s |
| Crash recovery data loss | 0 committed edits |

## Core Features (v1 Scope)

### Editing
- 2 video tracks, 2 audio tracks, 1 caption/text track
- Insert, overwrite, split, trim, ripple delete, move, slip, speed (0.25–4×), freeze frame
- Transitions: crossfade, dip to black/white, wipe, slide, zoom
- Transform: position, scale, rotation, anchor, crop, opacity

### Text & Captions
- Titles, lower thirds, caption presets
- Word-level highlight, SRT/VTT import/export
- Styled presets: clean, bold, outline, shadow, karaoke

### Audio
- Per-clip gain, pan, fades, ducking
- Track mixer, EBU R128 loudness, true peak
- Waveforms and min/max peaks per ~10ms bucket

### Analysis (via built-in skills)
- Whisper transcription with word timestamps
- Scene cut detection
- Beat detection (BPM, beat times)
- Silence/VAD ranges

### Agent Surface
- MCP + HTTP + CLI transports
- `op_preview` (dry-run with projected diff)
- `op_apply` (atomic batch, returns receipt)
- `op_preview` + `op_apply` for verified edits
- Skills/recipes: rough-cut, silence-cut, caption, vertical-reframe, beat-sync, music-duck, qc-deliver

### Export
- MP4 (H.264/AAC) output
- 1080p landscape and 1080×1920 vertical
- 720p proxy for fast scrubbing
- Deterministic render: same plan → same output
- Chunked/resumable export

### Project Bundle
- Local bundle, autosave, crash recovery
- OTIO export for interchange
- SQLite index for transcripts, scenes, beats, FTS, embeddings
- Proxies, thumbnails, waveforms keyed by content hash

## Architecture Principles

1. **Engine-first** — Every feature works without a window
2. **One document, one command bus** — UI, CLI, HTTP, MCP all submit the same typed ops
3. **One evaluator** — Preview, thumbnails, QC, and export call the same frame function
4. **Exact time** — Integer ticks, rational frame rates, no `f64` seconds in the model
5. **Deterministic by default** — No wall-clock in rendering; fixed frame stepping
6. **Local-first** — No account required; media stays on disk
7. **Agent-native** — Compact reads, dry-run, receipts, permissions, attribution
8. **UI is a client** — egui now; another frontend can replace it

## License

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the project by you shall be dual licensed as MIT OR Apache-2.0, without any additional terms or conditions.

See [LICENSE](LICENSE) for details.

## Get Started

```bash
# Clone the repo
git clone https://github.com/HarshuBuilds/Chamfer.git
cd Chamfer

# Explore the plan
cat plan.md

# The project structure
# - crates/: chamfer-time, chamfer-model, chamfer-ops, etc.
# - apps/: chamfer (desktop), chamferd (headless)
# - docs/: ADRs, provenance, skills
```

---

*This is an early-stage solo project. The roadmap runs from M0 Foundation (weeks 1-3) through M6 Depth (ongoing). Public alpha targeted at ~6 months for a focused full-time developer.*