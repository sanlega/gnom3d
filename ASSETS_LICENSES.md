[Español](ASSETS_LICENSES.es.md)

# Assets and licences

| Asset | Origin | Licence |
|---|---|---|
| `assets/icon.svg` | Initial repository | Owned by the repository owner |
| Fixture, truss and stage geometry | Procedural, in `crates/core/src/geometry.rs` | MIT OR Apache-2.0 (own) |
| Library data (`crates/core/src/fixtures.rs`) | Own estimates per fixture class | MIT OR Apache-2.0 (own) |
| Family models `assets/families/*.glb` | Generated with `tools/fixture_models/` (Blender, own scripts) | MIT OR Apache-2.0 (own) |
| Shaders `shaders/*.wgsl` | Own; ACES fit by K. Narkowicz (2015, public formula) | MIT OR Apache-2.0 |
| CCT→RGB | Approximation published by Tanner Helland (formula) | — |
| Real fixture library `crates/core/data/ofl_library.json` (479 types, 98 brands) | Converted with `tools/ofl/convert.py` from [Open Fixture Library](https://github.com/OpenLightingProject/open-fixture-library) | MIT (notice in `crates/core/data/OFL_LICENSE.txt`) |
| `midir` (MIDI / MTC input) | crates.io (`Boddlnagg/midir`) | MIT |
| `cpal` (audio / LTC input) | crates.io (`RustAudio/cpal`) | Apache-2.0 |
| `krilla`, `krilla-svg`, `usvg` (PDF reports) | crates.io (`LaurenzV/krilla`, `linebender/resvg`) | MIT OR Apache-2.0 |
| PDF typeface | The system sans-serif (Arial/Helvetica/DejaVu…), embedded as a subset when generating | The user's system font; none is distributed |

No 3D model, texture or manufacturer profile is distributed; manufacturer data comes only from Open
Fixture Library (MIT). Other Rust dependencies: see `Cargo.lock` (all under the usual permissive
licences of the ecosystem; adding `cargo deny` is still pending).
