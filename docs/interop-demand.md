# Interop demand check: AAF/OMF/`.prproj` vs OTIO/EDL/FCPXML/FCP7 XML

Status: research note (P-10, ADR-029). No importer is implemented. This note
compares user demand and implementation effort before any new exchange format
is scheduled. It uses public format facts and Chamfer's current interchange
only; no third-party project code was read, copied, or benchmarked.

## Current support

Chamfer exports and parses OpenTimelineIO JSON, CMX3600 EDL, FCPXML 1.9, and
FCP7 XML (`xmeml` v4) — see [interchange.md](interchange.md). All keep model
time exact and convert only at the document boundary. Round-trip tests allow
±1 frame for timecode rounding.

## Demand, from weakest to strongest for Chamfer's first users

Short-form creators and agent developers are the first users (AGENTS.md). For
them the common handoff is: move a cut into or out of a finishing tool,
camera, or social workflow, or let an agent read/write a timeline.

| Format | Typical user need | Fit for Chamfer users | Demand call |
|---|---|---|---|
| `.prproj` | Premiere Pro project files from editors or agency partners | Moderate. Editors often start in Premiere, but most share an XML/EDL/FCPXML or render rather than a project file. | Medium-low; wait for repeated requests |
| AAF | Audio post offices and broadcast picture lock | Low. AAF matters when audio finishing and embedded audio metadata are part of the job; short-form creators rarely deliver AAF. | Low for v1 |
| OMF | Legacy Avid/Pro Tools audio exchange | Very low. Superseded by AAF; legacy-only demand. | Do not build |
| OTIO / EDL / FCPXML / FCP7 XML | Agent interchange, Resolve/Premiere/FCP import, round-trip checks | High, already shipped. | Done |

## Effort and risk

| Format | What a clean-room parser/writer needs | Size and risk |
|---|---|---|
| `.prproj` | Gzip-compressed XML container with a proprietary, version-specific Adobe object graph, opaque base64 blobs, and no published stable schema. Each Premiere release can shift objects and references. | High continuous maintenance; very likely to break on new versions; weak test coverage without licensed fixtures |
| AAF | Structured storage (Microsoft CFB/OLE) container, SMPTE ST 377 object model, metadata sets, essence and descriptor handling, and timecode/locator rules. | High one-off effort (container + data model + essence policy) but a published standard, so behaviour is testable |
| OMF | Variant of the CFB container with its own older object model and Avid/Pro Tools quirks. | Medium-high effort for a format with near-zero new demand |

Secondary costs for any of the three: exchange fixtures (sample projects and
media) for tests, a licence review for any test assets, a round-trip
tolerance policy, and documentation that states what is not preserved (for
example effects, colour, captions).

## Recommendation

1. Keep OTIO, EDL, FCPXML, and FCP7 XML as the interchange set. They cover the
   first-user workflow and need no new dependency (they are hand-written
   text parsers in `chamfer-cli::interchange` and `chamfer-cli::otio`).
2. Do not add AAF, OMF, or `.prproj` import now. OMF is legacy-only. AAF is
   standardised but its audience (audio post) is outside the v1 scope. `.prproj`
   is the only format with recurring creator demand, and its version-dependent
   XML object graph makes a read-only importer a likely maintenance cost.
3. If `.prproj` demand is confirmed by users, the smallest useful step is a
   **read-only** importer for one current Premiere version with a clear
   "partial import" report, gated behind a new ADR. If audio post enters scope,
   evaluate **AAF** before `.prproj` because it has a published standard and
   testable semantics.
4. Reject any route that vendors code from another editor or adds an
   MPL-2.0/git-sourced dependency; keep `deny.toml` unchanged (ADR-029).

## Open questions for the next check

- How many users actually need to open Premiere/Resolve projects that arrive
  as `.prproj` rather than XML/EDL/FCPXML?
- Is audio-post handoff (AAF) ever requested in the first-user segment?
- Would a read-only `.prproj` importer need to carry media links only, or
  effects and captions too? The answer changes the effort class.
