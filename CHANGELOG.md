# Changelog

## 0.2.0 — 2026-12-15 — cierre de la Fase 1

- Importación GLB (`gnom3d_core::model`): jerarquía de nodos con transformaciones horneadas,
  normales generadas si faltan, validación de índices y tamaño (2 M triángulos máx.), malla
  embebida en el `.g3d` y deduplicada por contenido. Dibujada instanciada por asset.
- Cámaras como objetos de escena; «mirar por la cámara» en el escritorio.
- Escritorio: selección múltiple (Ctrl+clic) y por rectángulo, gizmos mover (W) y rotar (E)
  sobre toda la selección con snap (Ctrl), File → Import GLB, autoguardado cada 60 s con
  recuperación al arrancar.
- MCP: `scene_import_model`, `camera_create`, `render_capture_view` con `camera_id` (32 herramientas).

## 0.1.0 — 2026-12-15 — primera sección vertical

- Núcleo `gnom3d-core`: escena con ids estables, Command Bus con inversos (undo/redo, lotes
  atómicos, gestos), biblioteca genérica estimada, DMX (patch, conflictos, mapeo 16 bit),
  fotometría (cd desde lm, lux), geometría articulada, simulación de velocidad pan/tilt, `.g3d`.
- GNOM3D Engine (`gnom3d-renderer`, wgpu 30): forward HDR instanciado, haces volumétricos por
  cono analítico, ACES, 5 perfiles gráficos, captura headless.
- `gnom3d-artnet`: recepción ArtDmx y emisor de prueba.
- `gnom3d-mcp`: 30 herramientas, 6 recursos, 1 prompt, transacciones, stdio y Streamable HTTP.
- `gnom3d` (escritorio) y `gnom3d-cli` (new/info/validate/render/bench/artnet-test).
