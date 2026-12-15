# Recursos y licencias

| Recurso | Origen | Licencia |
|---|---|---|
| `assets/icon.svg` | Repositorio inicial | del propietario del repositorio |
| Geometría de aparatos, truss, escenario | Procedural en `crates/core/src/geometry.rs` | MIT OR Apache-2.0 (propio) |
| Datos de la biblioteca (`crates/core/src/fixtures.rs`) | Estimaciones propias por clase de aparato | MIT OR Apache-2.0 (propio) |
| Shaders `shaders/*.wgsl` | Propios; ACES fit de K. Narkowicz (2015, fórmula pública) | MIT OR Apache-2.0 |
| CCT→RGB | Aproximación publicada por Tanner Helland (fórmula) | — |
| `midir` (entrada MIDI / MTC) | crates.io (`Boddlnagg/midir`) | MIT |
| `cpal` (entrada de audio / LTC) | crates.io (`RustAudio/cpal`) | Apache-2.0 |

No se distribuye ningún modelo 3D, textura, perfil o ficha de fabricante. Resto de dependencias Rust: ver
`Cargo.lock` (todas con licencias permisivas habituales del ecosistema; pendiente añadir `cargo deny`).
