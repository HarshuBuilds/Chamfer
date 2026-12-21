# Interchange beyond OTIO (M6-07)

`chamfer-cli::interchange` exports and parses three additional formats next to
OTIO. All keep model time exact and convert only at the document boundary.

| Format | Export | Parse | Notes |
|---|---|---|---|
| CMX3600 EDL | `export_edl` | `parse_edl` | `TITLE`, `FCM: NON-DROP FRAME`, events with record/source timecode and `* FROM CLIP NAME` / `* SOURCE FILE`. Chamfer comments carry `* CHAMFER FPS: num/den` and `* CHAMFER TRACK: name|kind`. |
| FCPXML 1.9 | `export_fcpxml` | `parse_fcpxml` | `fcpxml/library/event/project/sequence/spine` with `<format frameDuration="den/nums">`, `<asset>`, and `<asset-clip offset/start/duration>`. `chamferTrack` / `chamferKind` attributes preserve track names and kinds. |
| FCP7 XML (`xmeml` v4) | `export_fcpxml_xml` | `parse_fcpxml_xml` | `<xmeml><sequence>` with `<rate>`, `<video>`/`<audio>` tracks, `<clipitem>` (`name`, `start`, `end`, `in`, `out`), and `<file><pathurl>`. |

## CLI

```
chamfer export-edl <bundle> [--output file.edl]
chamfer export-fcpxml <bundle> [--output file.fcpxml]
chamfer export-fcpxml-xml <bundle> [--output file.xml]
chamfer parse-edl <file>
chamfer parse-fcpxml <file>
chamfer parse-fcpxml-xml <file>
```

Export prints the document when `--output` is omitted, or writes it and prints
a summary. With `--json`, outputs are wrapped in JSON (`format`, counts, and
either `output` or `document`). Parse commands print tracks, kinds, clips, and
frame fields; `--json` gives the same structure as compact JSON.

## Round-trip tolerance

Frame positions and durations are compared in frames with ±1 frame tolerance
(`interchange::tolerance_frames`) to absorb timecode rounding. Fractional frame
rates are represented through the FPS comment (EDL), `frameDuration` (FCPXML),
or `timebase`+`ntsc` (FCP7 XML).

Tests: `cargo test -p chamfer-cli --test m6_interchange` covers all three
formats plus malformed-document rejection.

For why AAF, OMF, and `.prproj` are not part of the exchange set, see
[interop-demand.md](interop-demand.md).
