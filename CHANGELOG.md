# Changelog

## 0.1.0 — 2026-12-15 — primera sección vertical

- Núcleo `gnom3d-core`: escena con ids estables, Command Bus con inversos (undo/redo, lotes
  atómicos, gestos), biblioteca genérica estimada, DMX (patch, conflictos, mapeo 16 bit),
  fotometría (cd desde lm, lux), geometría articulada, simulación de velocidad pan/tilt, `.g3d`.
- GNOM3D Engine (`gnom3d-renderer`, wgpu 30): forward HDR instanciado, haces volumétricos por
  cono analítico, ACES, 5 perfiles gráficos, captura headless.
- `gnom3d-artnet`: recepción ArtDmx y emisor de prueba.
- `gnom3d-mcp`: 30 herramientas, 6 recursos, 1 prompt, transacciones, stdio y Streamable HTTP.
- `gnom3d` (escritorio) y `gnom3d-cli` (new/info/validate/render/bench/artnet-test).
