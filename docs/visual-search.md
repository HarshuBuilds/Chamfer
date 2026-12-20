# Visual search and subject tracking (M6-09)

## Embeddings

`chamfer_index::embed::frame_embedding(width, height, rgba)` builds a
deterministic 64-dimensional vector: a 4×4 spatial grid with mean R, G, B and
local luma contrast per cell, L2-normalized. `cosine_similarity` ranks stored
vectors. No model weights or network are used.

Storage in `index.sqlite`: table `visual_embeddings(asset_id, time_ticks,
vector BLOB, dim, label)` with primary key `(asset_id, time_ticks)`.

- `Index::put_embedding(asset_id, time_ticks, &vector, label)`
- `Index::list_embeddings(Option<&str>)`
- `Index::search_embeddings(&query, limit)` — cosine score descending, stable
  tie-break by asset id then time.
- `Index::clear_embeddings(asset_id)`

## Tools

- `visual_index {"samples"?, "asset_id"?, "label"?, "replace"?}` samples the
  current timeline (default 6, max 32 frames through `sample_frame_times`),
  renders each frame with the shared renderer, computes embeddings, and stores
  them (default asset id `timeline`; `replace` defaults true).
- `visual_search {"time_ticks", "limit"?}` embeds the rendered frame at that
  timeline time and returns ranked hits with `asset_id`, `time_ticks`, `score`,
  `label`. `source: "stored"` with `query_asset_id` + `time_ticks` queries by
  the nearest stored vector instead of rendering.

## Subject tracking

`chamfer_index::tracking::subject_focus(width, height, rgba)` estimates a
frame's foreground by color distance from the border-average background and
returns `(focus_x, focus_y, confidence)`. `track_subject(&[SampleFrame])`
builds `Subjects` hints (`start_ticks`, `end_ticks`, normalized `focus_x/y`,
optional `asset_id`).

Tool `subject_track {"samples"?, "asset_id"?, "store"?}` renders timeline
samples, tracks the subject, and (by default) stores hints as the `subjects`
analysis for the asset. `vertical-reframe` already consumes stored `subjects`
hints to place focus keyframes, so tracking output feeds auto-reframe directly.

Tests: `cargo test -p chamfer-index --test m6_visual` and the ffmpeg-gated
`cargo test -p chamfer-agent --test m6_tools ffmpeg_scopes_visual_search_subject_track_and_branch_render`.
