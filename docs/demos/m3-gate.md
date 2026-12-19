# M3 Gate Demo — Desktop MVP

**Gate:** A human and an agent edit the same timeline live through the desktop
app; the human sees the agent's edits with activity entries and pulses, undoes
the agent batch, and exports a video.

**Status:** Passed on 2026-12-19.

The demo is a reproducible script driven by
[`scripts/demo-m3.ps1`](../../scripts/demo-m3.ps1). It runs the real desktop UI
shell (`ChamferApp::ui` driven by the headless frame harness) with the embedded
local HTTP/WebSocket server on `127.0.0.1`, while an external agent acts over
raw HTTP.

## Run it

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\demo-m3.ps1
```

The script builds `target\debug\chamfer.exe` (or pass `-SkipBuild` after a
build / `-Binary target\release\chamfer.exe`), runs
`chamfer ui-script --gate-demo target\m3-gate-demo`, and checks the JSON
summary and the exported MP4. Generated media is kept in the gitignored
`target/m3-gate-demo` folder. `ffmpeg` and `ffprobe` must be on `PATH`.

Expected final line:

```text
M3 gate demo passed.
```

## What the scenario does

1. Generates `source.mp4` (testsrc2, 640x360, 30 fps, 2 s) and `music.wav`
   (440 Hz sine, 48 kHz stereo, 2 s) with FFmpeg.
2. Starts the embedded local server (`127.0.0.1:0`, ephemeral port) with the
   human owner (`local-human-token`) and one agent (`local-agent-token`), and
   opens the project in the desktop UI sharing that session.
3. Pumps UI frames and records the 7-panel layout (`top_bar`, `status_bar`,
   `media_bin`, `preview`, `inspector`, `timeline`, `bottom_tabs`).
4. The agent calls `media_import` over HTTP for the video and music; the
   receipt is `verified`. The UI pumps events and sees the assets live.
5. The agent calls `op_apply` over HTTP with two `add_clip` ops (V1 video, A1
   music); the receipt is `verified` at revision 2. The UI pumps events: the
   clip appears live, the activity feed gains an agent entry, and the clip
   pulses.
6. The human undoes the agent batch from the UI (`undo_batch(2)`); the agent
   confirms over HTTP (`timeline_get`) that the clip is gone.
7. The agent applies the final batch over HTTP: V1 video, A1 music, and one
   `add_caption` ("Live human + agent co-edit", outline preset), verified at
   revision 4. The UI sees it live.
8. The human starts an export from the UI render queue (`render_start`), polls
   jobs until `done`, and the script verifies the MP4 with `ffprobe`
   (h264, 640x360, 60 frames).

## Captured run output

Real run on 2026-12-19 with `target\debug\chamfer.exe` (`ui-script --gate-demo
target\m3-gate-demo`):

```json
{
  "activity_entries": 4,
  "activity_has_agent_entry": true,
  "agent_api_sees_undo": true,
  "agent_batch_revision": 2,
  "agent_clip_removed_after_undo": true,
  "agent_pulse_seen": true,
  "assets_imported": 2,
  "captions": 1,
  "export": {
    "bytes": 261910,
    "job_id": "job-1",
    "output": "target/m3-gate-demo/m3-gate.mp4",
    "probe": {
      "streams": [
        {
          "codec_name": "h264",
          "height": 360,
          "nb_frames": "60",
          "width": 640
        }
      ]
    },
    "started": true,
    "status": "done"
  },
  "final_clip_visible_live": true,
  "final_revision": 4,
  "human_sees_agent_clip_live": true,
  "human_undo_ok": true,
  "live_revision": 4,
  "media_seen_live": true,
  "ok": true,
  "open_ms": 182.5275,
  "panel_count": 7,
  "panels": [
    "bottom_tabs",
    "inspector",
    "media_bin",
    "preview",
    "status_bar",
    "timeline",
    "top_bar"
  ],
  "project_open": true,
  "receipts_verified": 3,
  "server_url": "http://127.0.0.1:51778",
  "session_id": "sess-3e9f289b4ced03f9"
}
```

(The `output` path was normalized here; the run printed the absolute work
folder path. The port and session id vary per run.)

## What this gate does not cover

- A real native window was not launched or viewed in this environment; the UI
  was driven frame-by-frame through the headless egui harness on the same
  `ChamferApp::ui` code path used by `eframe`.
- Audio output to a sound device is not implemented in v1 UI; the 48 kHz audio
  sample clock is the master transport clock.
