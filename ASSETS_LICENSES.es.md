[English](ASSETS_LICENSES.md)

# Recursos y licencias

| Recurso | Origen | Licencia |
|---|---|---|
| `assets/icon.svg` | Repositorio inicial | del propietario del repositorio |
| Geometría de aparatos, truss, escenario | Procedural en `crates/core/src/geometry.rs` | MIT OR Apache-2.0 (propio) |
| Datos de la biblioteca (`crates/core/src/fixtures.rs`) | Estimaciones propias por clase de aparato | MIT OR Apache-2.0 (propio) |
| Modelos de familia `assets/families/*.glb` | Generados con `tools/fixture_models/` (Blender, scripts propios) | MIT OR Apache-2.0 (propio) |
| Shaders `shaders/*.wgsl` | Propios; ACES fit de K. Narkowicz (2015, fórmula pública) | MIT OR Apache-2.0 |
| CCT→RGB | Aproximación publicada por Tanner Helland (fórmula) | — |
| Biblioteca de focos reales `crates/core/data/ofl_library.json` (479 tipos, 98 marcas) | Convertida con `tools/ofl/convert.py` desde [Open Fixture Library](https://github.com/OpenLightingProject/open-fixture-library) | MIT (aviso en `crates/core/data/OFL_LICENSE.txt`) |
| `midir` (entrada MIDI / MTC) | crates.io (`Boddlnagg/midir`) | MIT |
| `cpal` (entrada de audio / LTC) | crates.io (`RustAudio/cpal`) | Apache-2.0 |
| `krilla`, `krilla-svg`, `usvg` (informes PDF) | crates.io (`LaurenzV/krilla`, `linebender/resvg`) | MIT OR Apache-2.0 |
| Tipografía de los PDF | La sans-serif del sistema (Arial/Helvetica/DejaVu…), incrustada como subconjunto al generar | La del sistema del usuario; no se distribuye ninguna |

No se distribuye ningún modelo 3D, textura ni perfil de fabricante; los datos de fabricantes vienen solo de Open Fixture Library (MIT). Resto de dependencias Rust: ver
`Cargo.lock` (todas con licencias permisivas habituales del ecosistema; pendiente añadir `cargo deny`).
