# Provenance

Record third-party code/assets and their licenses here when added.

## Bundled fonts

| File | Source | License | License file |
|---|---|---|---|
| `tests/fixtures/fonts/Roboto-Regular.ttf` | Roboto (Google Fonts, `googlefonts/roboto-2` hinted static build) | Apache License 2.0 | `tests/fixtures/fonts/LICENSE-Roboto.txt` |
| `tests/fixtures/fonts/Roboto-Bold.ttf` | Roboto (Google Fonts, `googlefonts/roboto-2` hinted static build) | Apache License 2.0 | `tests/fixtures/fonts/LICENSE-Roboto.txt` |

The fonts are embedded in `chamfer-render` with `include_bytes!` so caption rasterization and golden-frame tests are deterministic across machines (DECISIONS.md ADR-012).
