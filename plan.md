# Chamfer — Build Plan

**One-liner:** A local-first, multiplayer editing engine where humans and agents share the same timeline, the same typed operations, and the same undo history.

| | |
|---|---|
| **Status** | Planning → Foundation |
| **Owner** | Solo |
| **Last updated** | 2026-12-19 |
| **License** | MIT OR Apache-2.0 |
| **First users** | Short-form creators + agent developers |
| **Stack** | Rust, wgpu, egui, FFmpeg sidecar, MCP |
| **Strategy** | Clean build; borrow load-bearing ideas, not incompatible code |

---

## 0. Executive summary

Chamfer is a video editor built around one idea: **an agent should be able to work like an editor, not like a chatbot that produces a finished file.**

That means:

- A real, non-destructive, multi-track timeline.
- Every edit is a typed, atomic, reversible operation.
- Humans and agents use the exact same operations and the same undo history.
- Agents can inspect the timeline compactly, preview a change, apply it, verify it, and see the result.
- A human can watch an agent edit live, take over, undo the agent's work, or approve a proposed plan.

The initial market is **short-form video** (vertical 9:16 cuts, captions, music, reframes, variants) and **agent developers** who need a programmable editing engine with an MCP/HTTP/CLI surface. Pro NLE breadth comes later.

The build is **engine-first**:

1. Headless engine + CLI.
2. Agent server + MCP.
3. Desktop editor (egui).
4. Short-form workflows.
5. Hardening and public alpha.

Target: **headless demo in ~3 months, live human+agent demo in ~5 months, public alpha at ~6 months, hardened alpha at ~8 months** for a focused full-time solo developer. Part-time roughly doubles it.

---

## 1. Why this exists

### 1.1 The problem

Today an agent that wants to edit video has three bad options:

1. **Drive a closed NLE through a scripting bridge.** Powerful, but proprietary, brittle, and not designed for agents. The agent often has to write code against a huge API, then guess whether the edit worked.
2. **Generate a video from a prompt or a JSON spec.** Fast, but not editing. No timeline, no review, no human collaboration, no fine control.
3. **Use a thin web editor with a pile of MCP tools.** Great demo, but shallow editing depth, single-writer assumptions, no verification, and browser limits on long media.

### 1.2 The bet

The winning tool is not "an AI button inside Premiere" and not "a prompt-to-video generator." It is an **editing environment designed for multiple editors — human and machine — from the protocol up.**

The moat is not the codec. It is:

- A stable, typed editing protocol.
- Verified edits (dry-run, receipts, read-back).
- Live multi-editor collaboration with attribution.
- A deterministic render pipeline that preview and export share.
- Short-form workflows that are genuinely faster than manual editing.

---

## 2. Prior art — what already exists (and what to take)

The "agents edit a real timeline over MCP" category is no longer empty. That is validation, not a reason to stop. The landscape as of late 2026, and what each project is actually worth to us:

| Project | What it is | Stack / license | What to take from it |
|---|---|---|---|
| **FilmCraft** | Pure-Rust pro NLE. Every menu item, slider, and drag is a typed command — 650+ commands exposed through the UI, CLI, JSON control channel, and MCP. Headless mode plus a live bridge into the open window. Own H.264/HEVC/ProRes/AAC codecs, wgpu compositor, exact integer time. ~20k stars. | Rust, MIT/Apache-2.0 | **The benchmark.** Engine-first crate layering; command parity across every surface; tick base `254,016,000,000/s`; content-keyed render cache; MCP `command_list` / `run` / `batch` + inspect + screenshot. |
| **AutoCut** | Agent-driven fork of FilmCraft. Local models for transcription, voice, music, generation. MCP-native. | Rust, MIT/Apache-2.0 | Local AI pipeline orchestration; "agent-driven editor" packaging. macOS-first for AI, so cross-platform is an opening. |
| **Diffusion Studio** | "Turn your agent into a video editor." Browser/desktop editor, `dapi` CLI, skills, MCP. Infinite canvas, HTML/WebGL/3D, agent-first UX. Editor + `dapi` + skills are MPL-2.0; the standalone core engine is free with a watermark unless licensed. | TS/WebCodecs, MPL-2.0 | Closest product and business model. Agent skills, CLI onboarding, open-core monetization, composition primitives. |
| **tellers-timeline** | Rust OTIO editing engine with Python/JS/Dart bindings. ID-addressed ops, overlap policies (`push` / `override` / `split_and_insert`), linked A/V, sanitize/validate, compact responses to save agent tokens. | Rust core, OSS | **API semantics.** This is how an agent timeline API should feel. |
| **CutVoke, Cutline, vidcut, vedit, OpenEdit, Frontstage, Pireel, Rushcut** | The 2026 wave of "MCP edits the live timeline" editors. Mostly TypeScript/browser, a few Python. 39–90 tools each. | MIT / AGPL / GPL mix | Live activity feed, presence, shared undo, atomic multi-clip batches, bounded frame inspection, durable render jobs, immutable export revision, preview contact sheets. |
| **DaVinci Resolve Studio 21.1** | Native MCP server built into Studio (Sep 2026); the free edition lost Python scripting. Community servers expose 100–390 tools. | Proprietary, $295 | Verified writes with read-back receipts, dry-run + confirm tokens, batch calls, interop expectations. Proof that "agent edits video" is now a mainstream expectation. |
| **Shotstack** | Cloud Edit-JSON API + embeddable Studio SDK + templates + render farm. | Proprietary SaaS | JSON edit format, embeddable editor, merge-field templates, render-at-scale architecture. |
| **Venturi, triM, Kerf, Tazama, BananaV, NasCut** | Rust NLEs of varying depth. | GPL-3.0 / AGPL / PolyForm | Proxies, frame cache, audio-clock playback, egui timeline patterns, OTIO round-tripping, hardware decode/encode. |
| **OTIO, MLT/GES, libopenshot, Remotion, Motion Canvas, Revideo, Etro** | Standards, engines, and programmatic motion frameworks. | Various OSS | Interchange format, timeline concepts, keyframe/effect ergonomics. Remotion now exports OTIO too. |

**How to read this table.** FilmCraft is the technical benchmark and the closest thing to this idea. Diffusion Studio is the closest product and business model. tellers-timeline is the API feel. The 2026 MCP-editor wave is the live-collaboration UX. Resolve proves the expectation is now mainstream. Shotstack is the cloud/render-at-scale path. Everything else is a source of specific, narrow ideas.

None of them combines all five of the things below. That combination is the opening.

### 2.2 The gap

Most projects are one of:

- A pro NLE with a bolt-on MCP.
- A thin browser editor with many MCP tools.
- A render API with a preview UI.

The part still wide open:

1. **Multi-editor collaboration.** Human + several agents on one project, with presence, attribution, locks, per-agent undo, and review.
2. **Verified agent edits.** Dry-run, projected diff, read-back receipts, QC — proof that the edit happened and is valid.
3. **Branches / versions.** An agent can try an idea on a branch, render it, and let a human cherry-pick.
4. **Headless-first infrastructure.** Run on a laptop, server, or CI; desktop UI is one client.
5. **Short-form workflow depth.** Silence removal, text-based editing, captions, beat sync, reframe, variants — not just generic cuts.

Those five are the product.

### 2.3 Borrow map

Take the **load-bearing ideas**, not the feature list.

| Area | Borrow | From |
|---|---|---|
| Engine architecture | Layered crates; engine headless; every action a command; UI/CLI/MCP parity | FilmCraft |
| Time | Integer ticks at `254,016,000,000/s`; exact 23.976/29.97/59.94 | FilmCraft |
| Render cache | Content-hash keyed segments; only invalidate what changed | FilmCraft, Owl Studio |
| Timeline API | ID-addressed ops; overlap policies; compact reads; sanitize/validate | tellers-timeline |
| Live agent UX | Activity feed, presence, agent pulses, shared undo, atomic batches | Cutline, vidcut, CutVoke, vedit |
| Agent verification | Dry-run, read-back receipts, confirm tokens, batch calls | DaVinci Resolve 21.1 MCP |
| Frame feedback | Bounded frame inspection, contact sheets, immutable export revision | OpenEdit |
| Onboarding | Skills, CLI, MCP-first setup, open-core | Diffusion Studio |
| Interchange | OTIO, FCPXML, XML, EDL; templates/merge fields | OTIO, Shotstack, Frontstage |
| Performance | Proxies, frame cache, audio clock, hardware decode/encode | Venturi, Kerf, triM |
| Local AI | Whisper, scene/beat analysis, local model orchestration | AutoCut, OpenEdit |
| UI patterns | Panel layout, timeline interactions, shortcuts | FilmCraft, triM, Kerf, OpenCut |

### 2.4 License firewall

- **Copy code only from MIT / Apache-2.0 / BSD / ISC**, with attribution.
- **MPL-2.0:** file-level copyleft. Prefer ideas; if reusing files, isolate them and keep notices.
- **GPL / AGPL / PolyForm:** ideas and UX only. Never paste code.
- **Proprietary:** interop and ideas only.
- Keep `docs/provenance.md` with columns: source, license, what was borrowed, where it landed.
- Run `cargo-deny` in CI for license and advisory checks.
- When in doubt, reimplement from the idea.

---

## 3. Users and jobs

### 3.1 Personas

**P1 — Short-form creator (primary human user)**
Has 30–120 minutes of raw footage. Needs a 30–90 second vertical video with captions, music, clean cuts, and 2–3 platform variants. Not a pro editor. Cares about speed, taste, and control.

**P2 — Agent developer (primary API user)**
Builds a product or pipeline that edits video. Needs a stable API/MCP, deterministic behavior, compact state, verification, and the ability to run headless.

**P3 — Hybrid editor**
Uses the desktop app while an agent works alongside them. Wants to watch, intervene, undo, approve, and keep final control.

**P4 — Headless pipeline**
Runs on a server or CI. Batch renders variants, applies templates, runs QC, returns artifacts.

### 3.2 Jobs to be done

| Job | Success looks like |
|---|---|
| Rough cut from rushes | Agent removes silences/filler, selects usable takes, assembles a coherent cut in minutes |
| Caption and style | Transcript → word-level captions → styled preset → export |
| Music and pacing | Beat-synced cuts, ducked music, loudness normalized |
| Reframe for 9:16 | Subject-aware crop or guided manual crop; safe areas respected |
| Variants | One edit → 16:9, 9:16, 1:1, 4:5 exports with platform settings |
| Review and fix | Human sees agent changes, undoes a batch, adjusts, keeps going |
| Automate | Developer calls the API from a script/app and gets a verified render |
| QC | Black frames, silence, loudness, caption speed, missing media flagged before delivery |

### 3.3 North-star demo

A folder of raw footage + a one-paragraph brief + a music track.

1. An agent imports, indexes, and proposes a plan.
2. Human approves or edits the plan.
3. Agent cuts a 60-second vertical video, removes silences, adds captions, ducks music, reframes.
4. Human watches live, fixes two cuts, and undoes one agent batch.
5. Export three variants + a QC report.

This demo is the product. Every milestone should move toward it.

---

## 4. v1 scope

### 4.1 In scope

| Area | v1 |
|---|---|
| Formats | MP4/MOV (H.264/AAC) in; MP4 (H.264/AAC) out; PNG/JPG/WAV/MP3 |
| Resolution | 1080p landscape and 1080×1920 vertical; 720p proxy |
| Timeline | 2 video tracks, 2 audio tracks, 1 caption/text track; unlimited clips per track |
| Editing | Insert, overwrite, split, trim, ripple delete, move, slip, speed 0.25–4×, freeze frame, linked A/V |
| Video effects | Transform (position/scale/rotation/anchor), crop, opacity, brightness/contrast/saturation, blur, sharpen, vignette, grain, LUT, fades |
| Transitions | Crossfade, dip to black/white, wipe, slide, zoom |
| Text/captions | Titles, lower thirds, caption presets, word-level highlight, SRT/VTT import/export |
| Audio | Per-clip gain, fades, pan, track mixer, music ducking, EBU R128 loudness, true peak |
| Keyframes | Every animatable parameter; linear, ease-in/out, bezier, hold |
| Analysis | Whisper transcript, scene cuts, beats, silence, loudness |
| Agent | MCP + HTTP + CLI; dry-run, receipts, permissions, activity feed, per-agent undo |
| UI | egui desktop: media, preview, timeline, inspector, captions, activity, render queue |
| Project | Local bundle, autosave, crash recovery, OTIO export |

### 4.2 Out of scope for v1

- 4K, HDR, 10-bit, ProRes, RAW, camera-specific formats.
- Own codecs (use FFmpeg).
- Multicam, compound clips, nested sequences.
- Full color grading suite, node compositor, masks, tracking.
- Plugins, marketplace, effect SDK.
- Cloud sync, teams, accounts, render farm.
- Mobile, web UI, Linux/macOS parity (Windows first).
- Branches and multi-agent locks (v2; per-agent undo and presence in v1).

### 4.3 Definition of done (v1)

- A new user can import footage and export a captioned 60s vertical video in under 20 minutes.
- An agent can do the same headless via MCP, with a verified receipt and QC report.
- A human can watch an agent edit live and undo the agent's last batch in one click.
- The project survives a forced kill during save and reopens without data loss.
- Export passes QC: no black/frozen frames, audio within target loudness, captions within reading speed, no missing media.

### 4.4 Success metrics

| Metric | Target |
|---|---|
| Time to first exported cut (new user) | < 20 min |
| Agent north-star task success | > 80% without human repair |
| 1080p30 playback, 2 video tracks | Smooth on a mid-range GPU |
| Scrub latency with proxy | < 100 ms |
| Export speed | ≥ 1× realtime with hardware encoder |
| Project open, 100 clips | < 2 s |
| Crash-recovery data loss | 0 committed edits |

---

## 5. Architecture

### 5.1 Principles

1. **Engine-first.** Every feature works without a window.
2. **One document, one command bus.** UI, CLI, HTTP, MCP all submit the same typed ops.
3. **One evaluator.** Preview, thumbnails, QC, and export call the same frame function.
4. **Exact time.** Integer ticks, rational frame rates, no `f64` seconds in the model.
5. **Deterministic by default.** No wall-clock in rendering; fixed frame stepping.
6. **Local-first.** No account required; media stays on disk.
7. **Agent-native.** Compact reads, dry-run, receipts, permissions, attribution.
8. **UI is a client.** egui now; another frontend can replace it.

### 5.2 Process model

The desktop app **embeds** the engine and the local server in one process. External agents connect to that local server. `chamferd` runs the same engine + server headless.

```
┌──────────────────────────────────────────────────────────────┐
│ chamfer (desktop)                                            │
│  ┌──────────────┐   ┌────────────────┐   ┌────────────────┐  │
│  │ chamfer-ui   │──▶│ chamfer-engine │◀──│ chamfer-server │◀─┼── agents (MCP/WS)
│  │ egui/wgpu    │   │ session, ops,  │   │ MCP, HTTP, WS  │  │
│  └──────────────┘   │ render, audio  │   └────────────────┘  │
│                     └────────────────┘                       │
└──────────────────────────────────────────────────────────────┘

chamferd (headless): chamfer-engine + chamfer-server + chamfer-cli
```

This avoids IPC between the UI and the preview, while still letting agents drive the same session.

### 5.3 Workspace layout

```
chamfer/
  Cargo.toml
  crates/
    chamfer-time/          # ticks, rational fps, timecode, ranges
    chamfer-model/         # project, sequence, track, clip, effect, keyframe, caption
    chamfer-ops/           # typed ops, validation, apply, invert, diff
    chamfer-store/         # project bundle, autosave, crash journal, migrations
    chamfer-media/         # FFmpeg sidecar, probe, decode, encode, proxies, thumbnails
    chamfer-compositor/    # wgpu render graph, effects, text, transitions
    chamfer-audio/         # decode/resample/mix, loudness, cpal output
    chamfer-index/         # transcripts, scenes, beats, search, embeddings
    chamfer-render/        # frame cache, preview, export jobs, QC
    chamfer-agent/         # MCP tools, permissions, receipts, skills
    chamfer-server/        # axum HTTP/WS, sessions, auth, presence
    chamfer-ui/            # egui panels, timeline widget, preview
    chamfer-cli/           # CLI client + headless commands
  apps/
    chamfer/               # desktop binary (engine + server + UI)
    chamferd/              # headless daemon
  docs/
    adr/
    provenance.md
    skills/
  skills/                 # built-in recipes
  tests/
    golden/
    fixtures/
```

### 5.4 Key decisions (ADRs)

| ADR | Decision | Why |
|---|---|---|
| 001 | Clean build, no fork | Protocol designed for agents; avoid inheriting alpha bugs and a fast-moving upstream |
| 002 | FFmpeg sidecar behind `MediaBackend` | Ship fast; avoid FFmpeg linking/build/licensing pain; swap to libav later |
| 003 | Op log, not CRDT timeline | Video edits are non-commutative; serialize and validate |
| 004 | Single evaluator | Preview/export/QC cannot drift |
| 005 | egui for v1 | Native wgpu preview, pure Rust, fastest solo path |
| 006 | Project bundle, not single file | Media/cache/history/index need a home; diffable project JSON |
| 007 | Integer ticks | Frame accuracy across 23.976/29.97/59.94 and audio rates |
| 008 | MIT OR Apache-2.0 | Maximum adoption and compatibility with borrowable code |

---

## 6. Domain model

### 6.1 Time

```rust
pub const TICKS_PER_SECOND: i64 = 254_016_000_000;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tick(pub i64);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameRate { pub num: u32, pub den: u32 } // 24000/1001

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TimeRange { pub start: Tick, pub duration: Tick }
```

- All model times are `Tick`.
- API accepts ticks and frame helpers; never seconds as `f64` in the model.
- `TICKS_PER_SECOND` divides common frame rates and 44.1/48 kHz exactly.
- Convert to seconds only at UI/API boundaries and for FFmpeg arguments.

### 6.2 Core entities

```rust
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub schema_version: u32,
    pub media: MediaPool,
    pub sequences: Vec<Sequence>,
    pub effect_registry: EffectRegistry,
    pub settings: ProjectSettings,
}

pub struct Sequence {
    pub id: SequenceId,
    pub name: String,
    pub settings: SequenceSettings, // width, height, fps, sample rate, color space
    pub tracks: Vec<Track>,
    pub markers: Vec<Marker>,
}

pub struct Track {
    pub id: TrackId,
    pub kind: TrackKind, // Video, Audio, Caption
    pub name: String,
    pub enabled: bool,
    pub locked: bool,
    pub muted: bool,
    pub solo: bool,
    pub clips: Vec<Clip>,       // sorted by timeline_start
    pub transitions: Vec<Transition>,
    pub effects: Vec<EffectInstance>,
}

pub struct Clip {
    pub id: ClipId,
    pub content: ClipContent,
    pub timeline_start: Tick,
    pub duration: Tick,
    pub speed: Speed,           // rational + reverse
    pub enabled: bool,
    pub link_group: Option<LinkGroupId>,
    pub effects: Vec<EffectInstance>,
}

pub enum ClipContent {
    Media(MediaClip),           // asset + source_range
    Text(TextClip),
    Caption(CaptionClip),
    Solid(SolidColor),
    Adjustment,
}

pub struct MediaClip {
    pub asset: AssetId,
    pub source_range: TimeRange,
    pub audio: AudioProps,
}

pub struct EffectInstance {
    pub id: EffectId,
    pub effect_type: EffectTypeId,
    pub enabled: bool,
    pub params: BTreeMap<String, AnimatedValue>,
}

pub struct AnimatedValue {
    pub default: ParamValue,
    pub keyframes: Vec<Keyframe>,
}

pub struct Keyframe {
    pub time: Tick,             // relative to clip start
    pub value: ParamValue,
    pub interp: Interpolation,  // Linear, EaseIn, EaseOut, EaseInOut, Bezier, Hold
}
```

### 6.3 Media and content hashing

```rust
pub struct Asset {
    pub id: AssetId,
    pub path: PathBuf,          // relative to project bundle when possible
    pub content_hash: Blake3Hash,
    pub probe: MediaProbe,      // duration, streams, fps, rotation, color
    pub proxy: Option<ProxyRef>,
    pub thumbnails: Vec<ThumbRef>,
    pub waveform: Option<WaveformRef>,
    pub analysis: AnalysisRefs,
}
```

- Media identity = content hash, not path.
- Proxies/caches/index keyed by hash.
- Missing media triggers relink flow; project remains valid.
- Import normalizes rotation and validates timebase; unsupported media fails with a clear error.

### 6.4 Project bundle

```
MyProject.chamfer/
  project.json                 # current snapshot, human-readable
  history/
    000001.jsonl               # op batches
    snapshots/000100.json      # periodic snapshots
  index.sqlite                 # transcript, scenes, beats, FTS, embeddings
  cache/
    frames/<hash>.bin
    renders/<hash>.mp4
  proxies/<asset_hash>/540p.mp4
  thumbs/<asset_hash>/<time>.jpg
  waveforms/<asset_hash>.bin
  autosave/
  logs/
```

- Atomic writes: temp file + rename.
- Crash journal: op log is written before the snapshot; replay on open.
- Schema version + migrations.
- Optional `.otio` export for interchange; the bundle is the source of truth.

### 6.5 Invariants

- Clips on a track do not overlap (transitions are separate entities spanning a boundary).
- Clip source range stays within asset duration after speed mapping.
- Linked A/V clips share timeline start/duration unless explicitly slipped.
- Track kind matches content (audio clip on audio track, etc.).
- Caption cues are sorted and non-overlapping.
- Keyframes are sorted and within clip range (or clamped).
- Sequence duration = max clip end.
- No dangling IDs.
- All mutations go through `Op` application and validation.

---

## 7. Edit engine

### 7.1 Op envelope

```rust
pub struct OpBatch {
    pub id: BatchId,
    pub actor: ActorId,
    pub base_revision: u64,
    pub intent: Option<String>,
    pub ops: Vec<Op>,
    pub dry_run: bool,
}

pub struct Receipt {
    pub ok: bool,
    pub revision: u64,
    pub applied: usize,
    pub changed: Vec<ChangeSummary>,
    pub warnings: Vec<Warning>,
    pub verified: bool,
    pub dirty_ranges: Vec<TimeRange>,
}
```

### 7.2 Op list (v1)

| Op | Purpose |
|---|---|
| `media.import` | Import files/folders, start probe/proxy/index |
| `clip.insert` | Insert/overwrite a clip at a time, with overlap policy |
| `clip.move` | Move clip in time or to another track |
| `clip.trim` | Trim in/out edge, optional ripple |
| `clip.split` | Split at a timeline time |
| `clip.delete` | Lift or ripple delete |
| `clip.set_speed` | Speed, reverse, freeze |
| `clip.set_content` | Replace text/caption/media content |
| `clip.set_audio` | Gain, pan, fades, ducking |
| `effect.add` | Add effect to clip/track/sequence |
| `effect.remove` | Remove effect |
| `effect.set_param` | Set static value or keyframes |
| `keyframe.set` | Set/remove keyframes on a param |
| `transition.add` | Add transition at an edit point |
| `transition.remove` | Remove transition |
| `track.add` / `track.remove` | Track management |
| `track.set` | Name, enabled, locked, muted, solo |
| `marker.add` / `marker.remove` | Sequence markers |
| `caption.set` | Replace caption cues |
| `sequence.set_settings` | Resolution, fps, color space |
| `project.set_settings` | Proxy/cache/model settings |

### 7.3 Overlap policies

- `reject` — fail if the insertion overlaps (default for programmatic safety).
- `override` — replace overlapping material, splitting existing clips.
- `push` — ripple insert; shift later material right.
- `split_and_insert` — split at boundaries, insert into the gap.
- `fit` — trim the inserted clip to the available gap (useful for B-roll).

### 7.4 Apply, undo, revisions

1. Validate `base_revision`; reject with a structured conflict if stale.
2. Validate every op against the current document and invariants.
3. Apply atomically; on any failure, roll back the whole batch.
4. Emit `ChangeSet` (before/after per entity) and `Receipt`.
5. Append to op log; update revision.
6. Push an undo entry (inverse ops or a snapshot for complex edits).
7. Broadcast changes to live clients.

- **Undo:** per batch, per actor, per session. A human can undo an agent's last batch or entire session.
- **History:** append-only log; snapshots every N batches.
- **Branches (v2):** fork at a revision; apply ops; diff; merge by applying the diff ops or cherry-picking batches.

### 7.5 Example op batch

```json
{
  "tool": "op_apply",
  "actor": "agent:claude",
  "base_revision": 42,
  "intent": "tighten opening and add captions",
  "ops": [
    {
      "type": "clip.trim",
      "clip": "clp_01",
      "edge": "out",
      "delta_ticks": -127008000000,
      "ripple": true
    },
    {
      "type": "clip.insert",
      "track": "trk_v1",
      "at_ticks": 0,
      "clip": {
        "content": { "media": { "asset": "ast_07", "source_in_ticks": 0, "source_out_ticks": 508032000000 } },
        "duration_ticks": 508032000000
      },
      "policy": "split_and_insert"
    },
    {
      "type": "effect.set_param",
      "target": { "clip": "clp_02" },
      "effect": "fx_01",
      "param": "opacity",
      "value": { "keyframes": [
        { "t": 0, "v": 0.0, "ease": "ease_out" },
        { "t": 508032000000, "v": 1.0 }
      ] }
    }
  ]
}
```

### 7.6 Receipt example

```json
{
  "ok": true,
  "revision": 43,
  "applied": 3,
  "changed": [
    { "id": "clp_01", "kind": "clip", "summary": "out -4.0s, ripple" },
    { "id": "clp_02", "kind": "clip", "summary": "inserted ast_07 at 0.0s" },
    { "id": "fx_01", "kind": "effect", "summary": "opacity keyframes set" }
  ],
  "warnings": [
    "gap 0.8s on V1 at 00:12.4",
    "caption line 3 exceeds 20 chars/sec"
  ],
  "verified": true,
  "dirty_ranges": [[0, 762048000000]]
}
```

---

## 8. Rendering

### 8.1 Media backend

```rust
pub trait MediaBackend {
    fn probe(&self, path: &Path) -> Result<MediaProbe>;
    fn decode_frame(&self, asset: &Asset, source_time: Tick, opts: DecodeOpts) -> Result<Frame>;
    fn decode_audio(&self, asset: &Asset, range: TimeRange) -> Result<AudioBuffer>;
    fn encode(&self, job: EncodeJob) -> Result<()>;
}
```

**v1 implementation:** FFmpeg sidecar.

- `ffprobe -show_streams -show_format -of json` for metadata.
- Decode to raw frames via `ffmpeg -ss ... -i ... -frames:v 1 -f rawvideo -pix_fmt rgba -`.
- Proxies: 540p H.264 all-intra (`-g 1`) for fast seeking.
- Export: pipe raw frames + mixed WAV to `ffmpeg` for encode/mux.
- Keep the trait so in-process `ffmpeg-next` can replace it later.

**Why not GStreamer GES/MLT:** fast to start, but stateful, hard to make transactional/deterministic, packaging pain, and custom GPU effects require plugins. The agent/collaboration layer is the moat; the engine must be fully controllable.

### 8.2 Decode pipeline

- Decode service with a thread pool and per-asset read-ahead.
- Seek requests cancel/restart the active decoder; frame cache absorbs scrubbing.
- Frame cache: LRU, keyed by `(asset_hash, source_frame, proxy_level, color_space)`.
- Proxies generated in the background on import; preview falls back to original until ready.
- Thumbnails at scene cuts + fixed interval; stored as JPEG/WebP.
- Waveform peaks (min/max per ~10 ms) stored as binary.

### 8.3 Frame evaluation

```rust
pub fn eval(sequence: &Sequence, t: Tick, media: &MediaBackend) -> RenderPlan;
```

For each video track, bottom-to-top:

1. Find active clips at `t`.
2. Map timeline time to source time (respect speed/reverse).
3. Decode source frame (proxy or original).
4. Apply clip effects with keyframes evaluated at local time.
5. Blend transitions with the neighboring clip using handles.
6. Composite onto the canvas (transform, opacity, blend mode).
7. Apply track effects.
8. Draw text/captions.
9. Apply output transform (LUT, color space, letterbox/fill).

The same plan drives preview, thumbnails, QC, and export.

### 8.4 Compositor

- `wgpu` device/queue; offscreen `Rgba16Float` render targets.
- Linear-light compositing; sRGB output.
- Effect pipelines cached by effect ID + param layout + output format.
- WGSL shaders for v1 effects:
  - Transform, crop, opacity
  - Brightness/contrast/saturation
  - Separable Gaussian blur, sharpen
  - Vignette, grain
  - 3D LUT
  - Chroma key (optional)
- Transitions:
  - Crossfade (mix)
  - Dip to black/white
  - Wipe (mask)
  - Slide/zoom (transform + mix)
- Text:
  - `cosmic-text` for shaping/layout.
  - Rasterize caption/title blocks to cached textures; animate on GPU.
  - Word-level highlight: layout boxes + a rounded highlight rect behind the active word.
  - Presets: clean, bold, outline, shadow, karaoke.
- CPU fallback renderer for correctness tests (optional v1.5; useful for CI).

### 8.5 Export

- `RenderJob` with sequence, range, settings, output path.
- Sequential frame loop with decode-ahead and encode in a separate thread.
- Audio mixed offline to float WAV first.
- Frames piped to FFmpeg as raw RGBA (v1) or NV12 (v1.5).
- Chunked/resumable: render GOP-aligned segments, concatenate on success.
- Hardware encoder preferred; software fallback (OpenH264) where available.
- Determinism: fixed frame stepping, no wall-clock; golden-frame tests.
- Progress events + cancel; durable job state in SQLite.

### 8.6 QC

Generate `qc_report.json` + human summary:

- Black frames, frozen frames.
- Silence, clipping, integrated loudness (LUFS), true peak.
- Caption reading speed (CPS), line length, safe-area overflow.
- Missing/offline media.
- Duration/stream mismatches.
- A/V sync drift.

---

## 9. Audio

- Decode to float PCM at 48 kHz (resample with `rubato`).
- Per-clip: gain, pan, fade in/out, speed (resample), effects.
- Track: gain, pan, mute/solo, effect chain.
- Master: limiter, loudness normalization (ITU-R BS.1770 / EBU R128).
- Ducking: sidechain from dialogue track to music bus.
- Preview: audio callback pulls blocks; **audio clock is the master clock**; video follows audio.
- Export: offline mix to float WAV; encode AAC.
- Waveforms: min/max peaks per bucket; mipmapped for zoom levels.

---

## 10. Agent surface

### 10.1 Transports

- **MCP** (stdio for local clients; streamable HTTP for the daemon).
- **HTTP/JSON** for apps and scripts.
- **WebSocket** for live events and presence.
- **CLI** for humans and shell scripts.

All write paths go through the same op bus.

### 10.2 MCP tools (v1)

| Tool | Type | Purpose |
|---|---|---|
| `capabilities` | read | Supported formats, effects, transitions, limits |
| `project_summary` | read | Name, sequences, duration, tracks, media count, revision |
| `timeline_get` | read | Clips in a time range/tracks, compact by default |
| `clip_get` | read | Full clip details incl. effects/keyframes |
| `media_list` | read | Assets, metadata, proxy/index status |
| `media_probe` | read | Probe one file without importing |
| `transcript_get` | read | Words, speakers, ranges; optional query |
| `scenes_get` | read | Scene cuts + thumbnails |
| `beats_get` | read | BPM, beat times, downbeats |
| `render_frame` | read | PNG at a time; optional overlay/safe areas |
| `render_contact_sheet` | read | Grid of frames for review |
| `qc_report` | read | Current QC findings |
| `history_list` | read | Recent batches, actors, summaries |
| `presence_get` | read | Human playhead/selection, active agents |
| `op_preview` | write (dry-run) | Projected diff, warnings, estimated cost |
| `op_apply` | write | Atomic batch; returns receipt |
| `undo` | write | Undo by batch/actor/session |
| `media_import` | write | Import files/folders; start probe/proxy/index |
| `analysis_start` | write | Transcript/scenes/beats/embeddings |
| `render_start` | write | Start export job |
| `job_status` / `job_cancel` | read/write | Job control |
| `recipe_run` | write | Run a named skill/recipe |

Keep the surface small and orthogonal. Prefer `op_apply` over one tool per edit. Add a scripting/recipe escape hatch rather than 100 ad-hoc tools.

### 10.3 Read semantics

- Return compact summaries by default: IDs, times, names, effect names, warnings.
- Full details only on `clip_get` or explicit `detail: "full"`.
- Never dump the whole timeline unless asked.
- Include `revision` in every response so agents can detect staleness.
- Include `next_actions` hints for common follow-ups (optional).

### 10.4 Write semantics

- Every batch is atomic: all ops apply or none.
- `base_revision` required; stale writes rejected with conflict details.
- Dry-run returns the projected diff and validation warnings.
- Destructive ops (delete, overwrite, ripple) can require a confirm token.
- Receipt includes `verified: true/false` from read-back checks.
- Batch size limits and render budgets enforced per actor.

### 10.5 Permissions and safety

| Mode | Behavior |
|---|---|
| `read_only` | Read tools only |
| `suggest` | `op_preview` only; writes create proposals for human approval |
| `edit` | Writes allowed; destructive ops need confirm |
| `autopilot` | Writes + renders within budgets; still audited |

- Actor identity from token/session.
- Scopes: project, sequence, tracks, read/write.
- Folder allowlist for media import/export.
- Locks/leases for long recipes; optimistic concurrency for short batches.
- Audit log: actor, intent, ops, timestamp, receipt.
- Kill switch: revoke an agent session; all its locks released.

### 10.6 Skills / recipes

Versioned markdown + JSON recipes under `skills/` and project `.chamfer/skills/`.

Built-in v1 skills:

- `rough-cut` — analyze, remove silences/filler, select takes, assemble.
- `silence-cut` — VAD/transcript-based silence removal.
- `caption` — transcribe, caption, style, export SRT/VTT.
- `vertical-reframe` — 9:16 crop with subject tracking (manual fallback).
- `beat-sync` — cut to beat grid.
- `music-duck` — duck music under dialogue.
- `qc-deliver` — QC + export variants.

A skill is a recipe over ops + analysis, not a hidden model. Agents can read, edit, and create skills.

### 10.7 Example agent flow

```
project_summary
media_import { path: "D:/footage/day1" }
analysis_start { transcript: true, scenes: true, beats: true }
transcript_get { query: "hook" }
op_preview { ops: [...rough cut...] }
op_apply { ops: [...], intent: "rough cut v1" }
render_contact_sheet { times: [0, 5, 10, 15] }
op_apply { ops: [...captions...] }
render_start { preset: "vertical-1080p", output: "out/v1.mp4" }
job_status { id: "..." }
qc_report
```

---

## 11. Live collaboration

### 11.1 Events

WebSocket messages:

- `hello { revision, snapshot? }`
- `ops { batch, changes }`
- `presence { actor, playhead, selection, mode }`
- `job { id, progress, status }`
- `log { level, message }`

Client → server:

- `subscribe { since_revision }`
- `presence_set { playhead, selection }`
- `op_apply` (same schema as MCP)
- `render_frame_request`

If a client is behind, it requests a snapshot instead of replaying unbounded history.

### 11.2 UI behavior

- Agent edits pulse on the timeline; changed clips are highlighted briefly.
- Activity feed: actor, intent, diff summary, time, undo button.
- Presence: agent cursor/selection, human playhead/selection shared as context.
- Follow mode: camera follows the agent's current edit.
- Review mode: agent submits a proposal; human sees before/after and approves/rejects.
- Per-agent undo: undo the agent's last batch or entire session.
- Locks: show leases on tracks/clips; prevent fighting.

### 11.3 Conflict handling

- Optimistic concurrency: `base_revision` check.
- On conflict: return the changed entities and a suggested rebase.
- For v1, reject and ask the agent to re-read; no automatic merge.
- v2: branches + diff/merge.

---

## 12. Perception

`chamfer-index` builds a local index per asset, keyed by content hash.

| Provider | v1 | Output |
|---|---|---|
| Transcriber | whisper.cpp via `whisper-rs` | Word timestamps, segments, language |
| Scene detector | FFmpeg scene score or histogram diff | Cut times + thumbnails |
| Beat detector | Spectral flux/onset | BPM, beat times |
| Loudness | EBU R128 | LUFS, true peak, short-term |
| Silence/VAD | Energy + transcript gaps | Silence ranges |
| Embeddings (v1.5) | ONNX/candle CLIP/SigLIP | Shot/visual search |
| Face/subject (v1.5) | ONNX detector | Reframe hints |

Storage: SQLite (`assets`, `transcripts`, `words`, `scenes`, `beats`, `embeddings`) + FTS5 for transcript search. Analysis jobs are background, cancellable, resumable. Local-first; remote providers only with user keys and explicit opt-in.

---

## 13. Desktop UI

### 13.1 Why egui

- Native wgpu preview in the same process; no frame streaming.
- Pure Rust; one build; single binary.
- Immediate mode suits a state-heavy timeline editor.
- Proven in Rust NLEs (FilmCraft, triM, SiloCut, Genesis).
- `egui_dock`/`egui_tiles` for panels; custom painting for the timeline.

**Weaknesses and mitigations:**

| Weakness | Mitigation |
|---|---|
| Default "dev tool" look | Custom theme, bundled fonts, icon set, spacing |
| Text input/IME | Test early; dedicated captions panel; fallback simple editor |
| Accessibility | Acceptable for v1; revisit later |
| Native menus | `muda` or custom menu bar; native dialogs via `rfd` |
| Docking complexity | Fixed 4-panel layout with resizable splitters; docking later |
| Immediate-mode state | Keep UI state separate; all edits via ops |

If egui polish becomes the bottleneck after month 6, add a Tauri/React client. Do not switch the engine.

### 13.2 Layout

```
┌────────────────────────────────────────────────────────────┐
│ Top bar: project · sequence · undo/redo · export · agents  │
├───────────────┬────────────────────────────┬───────────────┤
│ Media         │ Preview + transport        │ Inspector     │
│ bins/search   │ safe areas · transform     │ effects/audio │
│               │                            │ keyframes     │
├───────────────┴────────────────────────────┴───────────────┤
│ Timeline: ruler · tracks · clips · waveforms · transitions │
├────────────────────────────────────────────────────────────┤
│ Tabs: Activity / Captions / History / Render queue         │
└────────────────────────────────────────────────────────────┘
```

### 13.3 Timeline interactions

- Select, multi-select, drag move, trim edges, razor split, ripple delete.
- Slip, slide, roll (v1.5).
- Snapping to clip edges, playhead, markers, beats.
- Linked A/V selection and movement.
- Track mute/solo/lock; sync lock.
- Zoom/pan with wheel/gestures; fit sequence.
- Keyframe lanes under clips; add/remove/drag keyframes.
- Waveforms and thumbnails on clips.
- Context menus; keyboard shortcuts.

### 13.4 Preview

- wgpu texture displayed via egui.
- Playback driven by audio clock; frame stepping; J/K/L shuttle.
- Safe-area guides (9:16, 1:1, 4:5), title-safe, action-safe.
- Transform gizmo for position/scale/rotation.
- Before/after compare; loop in/out.
- Quality toggle: proxy/original.

### 13.5 Agent panel

- Connected agents with mode and permissions.
- Activity feed with diffs and undo.
- Follow agent; approve/reject proposals.
- Locks/leases visualization.
- "Undo agent session" and "revoke agent" actions.

### 13.6 Keyboard (v1)

| Key | Action |
|---|---|
| Space | Play/pause |
| J/K/L | Shuttle reverse/pause/forward |
| ←/→ | Frame step |
| Shift+←/→ | 10 frames |
| I/O | Mark in/out |
| S | Split at playhead |
| Q/W | Ripple trim to playhead |
| V | Selection tool |
| Delete | Ripple delete |
| Ctrl+Z / Ctrl+Shift+Z | Undo/redo |
| Ctrl+S | Save |
| Ctrl+E | Export |

---

## 14. Quality

### 14.1 Testing pyramid

- **Unit:** time math, op apply/invert, invariants, OTIO conversion.
- **Property:** random op sequences preserve invariants; undo restores state.
- **Golden:** model → eval plan; frame snapshots (local GPU, perceptual tolerance); audio mix hashes.
- **Oracle:** decode/encode compared with FFmpeg outputs.
- **Integration:** CLI scenario import → cut → export → probe.
- **Crash:** kill during save; reopen; verify op log replay.
- **Performance:** import, scrub, playback, export benchmarks.

### 14.2 Targets

| Metric | Target |
|---|---|
| Scrub latency (proxy) | < 100 ms |
| 1080p30 playback, 2 video tracks | Smooth on mid-range GPU |
| Export | ≥ 1× realtime with hardware encoder |
| Project open, 100 clips | < 2 s |
| Memory, 10 min 1080p project | < 2 GB |
| Crash recovery | 0 committed edits lost |

### 14.3 CI

- `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`.
- `cargo deny` for licenses/advisories.
- Build Windows (primary), macOS/Linux later.
- Golden tests on a GPU runner or locally; skip with a clear marker if unavailable.

---

## 15. Roadmap (solo)

Assumes ~30+ focused hours/week. Part-time: multiply by 1.5–2×.

| Phase | Weeks | Deliverable | Gate |
|---|---|---|---|
| **M0 Foundation** | 1–3 | Workspace, time, model, ops/undo, project bundle, CLI, OTIO | Script a 3-clip cut from CLI; undo/redo; reopen |
| **M1 Render core** | 4–9 | FFmpeg sidecar, probe/decode, proxies, wgpu compositor, effects v1, text, audio mix, MP4 export, frame/contact sheet | CLI cuts a 60s video; preview frame == export frame |
| **M2 Agent MVP** | 10–13 | `chamferd`, HTTP/WS, MCP tools, dry-run/receipts, skills | Claude Code builds a captioned 60s vertical video headless |
| **M3 Desktop MVP** | 14–21 | egui app, embedded server, timeline, preview playback, inspector, activity feed, undo | Human + agent edit the same timeline live on video |
| **M4 Short-form workflows** | 22–27 | Whisper, captions, text-based editing, silence/filler, scenes, beats, reframe, variants | "Rough cut + captions + music + 3 variants" in one session |
| **M5 Alpha hardening** | 28–33 | QC, performance, autosave/recovery, packaging, docs, onboarding | 10 external testers finish real videos |
| **M6 Depth** | ongoing | Keyframes/curves, more effects/transitions, color, audio DSP, branches, OTIO/FCPXML, plugin SDK | Pro-ish depth and interop |

### 15.1 Public milestones

- **Week 13:** headless demo video — an agent cuts a real video from raw footage.
- **Week 21:** live demo — human and agent on the same timeline, with undo and activity feed.
- **Week 27:** public alpha — short-form workflows, Windows build, docs.
- **Week 33:** hardened alpha / beta — QC, recovery, performance, testers.

### 15.2 What ships at each gate

- **M0:** CLI + project file + tests. No UI.
- **M1:** renderer + export. No agent.
- **M2:** agent-only product. This is already useful to developers.
- **M3:** human product. This is the demo.
- **M4:** short-form product. This is the alpha.
- **M5:** reliable product. This is the beta.

---

## 16. Solo execution strategy

### 16.1 Cadence

- Monday: plan the week against the milestone gate.
- Daily: one meaningful commit; keep `main` green.
- Friday: demo to yourself; record a short clip; write a devlog.
- End of phase: gate checklist; do not start the next phase if the gate fails.

### 16.2 Build order discipline

- Engine before UI.
- Ops before widgets.
- Tests before effects.
- One evaluator before export.
- Headless demo before live demo.

### 16.3 Dogfood

- Use the tool to edit its own demo videos as soon as M1.
- Use agents (Claude Code/Codex) to write code against the op schema and tests.
- Keep a `docs/backlog.md`; every idea must map to a v1 user journey or wait.

### 16.4 Time budget

| Area | Share |
|---|---|
| Engine (model/ops/media/render/audio) | 55% |
| UI | 25% |
| Agent/API/server | 10% |
| Tests/QA | 5% |
| Docs/packaging/community | 5% |

### 16.5 What to defer

- Own codecs.
- GStreamer GES/MLT engine.
- Plugin system.
- Cloud/teams/accounts.
- Mobile/web UI.
- Full color grading.
- Multicam/compound clips.
- 4K/HDR.
- Branches/multi-agent locks (v2).
- macOS/Linux parity (after Windows alpha).

---

## 17. Licensing, packaging, monetization

### 17.1 License

- **MIT OR Apache-2.0** for the project.
- `NOTICE` + `docs/provenance.md` for borrowed code.
- `cargo-deny` in CI.

### 17.2 FFmpeg and codecs

- v1: external FFmpeg sidecar (user-installed or bundled LGPL build).
- Avoid bundling GPL `libx264` in an MIT/Apache app.
- Prefer hardware encoders (NVENC/AMF/QSV/VideoToolbox) and OpenH264 software fallback.
- If the project later adopts GPL, the calculus changes — decide deliberately, not by accident.
- Document codec support and limitations.

### 17.3 Packaging

- Windows first: portable ZIP + MSI (WiX or `cargo-wix`).
- Bundle FFmpeg? Provide a setup check + optional download; avoid license surprises.
- Auto-update later (`self_update` or a custom updater).
- macOS/Linux after the Windows alpha.

### 17.4 Monetization (open-core)

Free local editor + agent API. Paid:

- Cloud render farm / batch rendering.
- Team sync server / shared projects.
- Hosted AI credits (transcription, generation).
- Enterprise SSO/audit.
- Template/skill marketplace.

No watermark, no feature crippling. The code is the adoption engine; services are the business.

---

## 18. Risks and mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| FilmCraft dominates the "Rust NLE + MCP" space | High | High | Differentiate on collaboration, verification, short-form workflows, headless server |
| Scope creep | High | High | v1 in/out table; gate checklist; backlog parking |
| Preview/export divergence | Medium | High | Single evaluator; golden-frame tests |
| egui UI polish/accessibility | Medium | Medium | Custom theme; UI crate boundary; Tauri client later |
| FFmpeg sidecar performance | Medium | Medium | Proxies, frame cache, read-ahead; `MediaBackend` trait for libav |
| Encoder licensing | Medium | High | Hardware encoders, OpenH264; avoid GPL x264 by default |
| Agent reliability | High | High | Typed ops, dry-run, receipts, validation, small tool surface |
| Media edge cases (VFR, rotation, HDR) | High | Medium | Normalize on import; clear errors; support matrix |
| GPU driver differences | Medium | Medium | CPU fallback/tolerance tests; test on Windows first |
| Solo burnout | Medium | High | Milestones, public demos, scope discipline, breaks |

---

## 19. First 14 days

### Days 1–2 — Repo and guardrails

- [ ] Create workspace, `crates/`, `apps/`.
- [ ] CI: fmt, clippy, test, `cargo-deny`.
- [ ] LICENSE-MIT, LICENSE-APACHE, README, CONTRIBUTING.
- [ ] `docs/adr/` with ADR-001..008.
- [ ] `docs/provenance.md` with the borrow map.

### Days 3–5 — Time and model

- [ ] `chamfer-time`: `Tick`, `FrameRate`, `TimeRange`, timecode.
- [ ] Tests for 23.976/29.97/59.94 and 48 kHz.
- [ ] `chamfer-model`: project/sequence/track/clip/effect/keyframe/caption.
- [ ] Serde + JSON Schema (`schemars`).
- [ ] Round-trip tests.

### Days 6–8 — Ops

- [ ] `Op` enum + `OpBatch` + `Receipt`.
- [ ] `apply`, `invert`, `validate`.
- [ ] Overlap policies.
- [ ] Invariant checks.
- [ ] Property tests: random ops preserve invariants; undo restores state.

### Days 9–10 — Store

- [ ] Project bundle layout.
- [ ] Atomic save, autosave, crash journal.
- [ ] Schema version + migration stub.
- [ ] Reopen/replay test.

### Days 11–12 — CLI

- [ ] `chamfer init`, `import`, `probe`, `add-clip`, `split`, `trim`, `inspect`.
- [ ] `chamfer export-otio`.
- [ ] Human-readable output + `--json`.

### Days 13–14 — Golden path

- [ ] Build a 3-clip timeline from CLI.
- [ ] Undo/redo.
- [ ] Save, kill, reopen, verify.
- [ ] Export OTIO and inspect.
- [ ] Record a 30-second terminal demo.

---

## 20. Open questions

1. **Full-time or part-time?** The roadmap assumes full-time. If part-time, the alpha moves to 12–16 months.
2. **Windows-first?** Assumed yes. macOS/Linux after the alpha.
3. **Name clearance:** `chamfer` is clean on crates.io/GitHub and `chamfer.dev`/`chamfer.video` resolve as free; run a formal trademark search before public launch.
4. **FFmpeg distribution:** require user-installed FFmpeg, or bundle an LGPL build? v1 can support both.
5. **Do you want a companion `docs/` set** (architecture, ops, MCP, UI) generated from this plan?
6. **Do you want to build in public?** Weekly devlogs and demo clips will help with contributors and early users.

---

## Appendix A — Glossary

| Term | Meaning |
|---|---|
| Tick | Integer time unit; `254,016,000,000` per second |
| Op | Typed, atomic edit operation |
| Batch | Group of ops applied atomically |
| Revision | Monotonic project version after each batch |
| Receipt | Result of a batch: changes, warnings, verification |
| Dry-run | Preview a batch without applying it |
| Proxy | Low-resolution media used for editing preview |
| Evaluator | Pure function that renders a frame from the document |
| Branch | Forked project history for safe experimentation (v2) |
| Skill/recipe | Named, versioned sequence of ops + analysis |
| Presence | Live cursor/playhead/selection of an actor |

## Appendix B — Reference links

- FilmCraft: https://github.com/storytold/filmcraft
- AutoCut: https://github.com/moheshmohan/AutoCut
- Diffusion Studio: https://github.com/diffusionstudio/editor
- Diffusion Studio Core: https://github.com/diffusionstudio/core
- tellers-timeline: https://github.com/tellers-ai/tellers-timeline
- CutVoke: https://github.com/frankShan001/CutVoke
- Cutline: https://github.com/Aepzie/cutline
- vidcut: https://github.com/mao-data/vidcut
- vedit: https://github.com/metiutek/editorvideo-ai
- OpenEdit: https://github.com/AH64-dll/OpenEdit
- Frontstage: https://github.com/x777/frontstage
- Pireel: https://github.com/pireel/pireel
- Rushcut: https://github.com/RFingAdam/rushcut
- DaVinci Resolve MCP (community): https://github.com/samuelgursky/davinci-resolve-mcp
- Shotstack: https://shotstack.io/
- OpenTimelineIO: https://github.com/AcademySoftwareFoundation/OpenTimelineIO
- GStreamer Editing Services: https://gstreamer.freedesktop.org/documentation/gst-editing-services/
- Venturi: https://github.com/VenturiVideo/Venturi
- triM: https://github.com/MOzcelik14/triM
- Kerf: https://github.com/OrellBuehler/kerf
- Tazama: https://github.com/MacCracken/tazama
- Remotion: https://www.remotion.dev/
- Motion Canvas: https://motioncanvas.io/
- Etro: https://github.com/etro-js/etro
