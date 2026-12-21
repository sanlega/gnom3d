[English](MCP.md)

# MCP — gnom3d-mcp

Servidor Model Context Protocol del núcleo GNOM3D. Versiones negociadas: 2025-11-25, 2025-06-18,
2025-03-26, 2024-11-05 (si el cliente pide otra, se responde la más reciente).

## Ejecutar

| Modo | Comando |
|---|---|
| stdio, headless | `gnom3d-mcp --root <carpeta> [--project show.g3d] [--read-only]` |
| HTTP, headless | `gnom3d-mcp --root <carpeta> --http 127.0.0.1:7431 [--token T]` |
| HTTP dentro de la app (edita lo que ves) | `gnom3d --mcp-http 127.0.0.1:7431` o espacio **Agentes** → *Iniciar servidor MCP* |

Endpoint HTTP: `POST /mcp` (JSON-RPC, respuesta `application/json`; notificaciones → 202).

## Herramientas (47)

Nombres `area_accion` (los clientes rechazan puntos). Todas devuelven `structuredContent` con
`status`, `affected`, `warnings`, `undo_available`, `transaction` cuando modifican.

| Enunciado | Implementado |
|---|---|
| project.create / open / save / get_info / validate | `project_create`, `project_open`, `project_save`, `project_get_info`, `project_validate` |
| scene.list_objects / get_object / create_object / update_object | `scene_list_objects` (paginado, filtros, incluye `parent` y posición mundial), `scene_get_object`, `scene_create_object` (cualquier tipo, también truss con `profile`/`arc_radius`, `tower`, `hoist`, `stand`, `platform`, `ramp`, `railing`, `barrier`, `lectern`, `table`, `tent`, `drape`, `line_array`, `speaker`, `column`: piezas genéricas, solo visuales), `scene_update_object` |
| scene.set_parent | `scene_set_parent` (colgar de un padre o soltar con `parent:null`; `keep_world:true` por defecto, rechaza ciclos) |
| scene.delete_object | `scene_delete_objects` (requiere `confirm:true`) |
| scene.duplicate_object / create_array | `scene_duplicate_object` (count + offset = array lineal) |
| scene.batch_execute / undo / redo | `scene_batch_execute` (atómico), `scene_undo`, `scene_redo` |
| transacciones | `transaction_begin`, `transaction_diff`, `transaction_commit`, `transaction_rollback` |
| venue.create_stage / create_truss / create_led_screen | `venue_create_stage`, `venue_create_truss`, `venue_create_led_screen` (pantalla LED DMX hasta 64×36 px), `venue_set_screen_media` (imagen o clip PNG que se ve hasta que llega DMX a la pantalla, `fps` 0 = primer fotograma; `scene_get_object` lo resume como `{fps, frames}` y `scene_update_object` conserva los fotogramas) |
| fixture.search_library / get_specifications / add | `fixture_search_library`, `fixture_get_specifications`, `fixture_add` (count, spacing, hung) |
| fixture.set_attributes / lighting.set_color / set_intensity | `fixture_set_attributes` (ids o `all`; también `cell_colors`, `strobe_hz`, `iris`, `frost`, `gobo`, `gobo_rpm`, `prism`, `prism_rpm`) |
| fixture.auto_patch / get_dmx_state | `fixture_auto_patch`, `fixture_set_patch`, `fixture_get_dmx_state` |
| lighting.calculate_illuminance | `lighting_calculate_illuminance` (lux, min/max/media, uniformidad) |
| atmosphere.set_density / configure_haze | `atmosphere_set` |
| render.capture_view | `render_capture_view` (devuelve imagen PNG; cámara por parámetros o `camera_id`) |
| camera.create | `camera_create` (cámara persistente en la escena) |
| scene.align / distribute / create_array | `scene_arrange` (align, distribute), `scene_array` (lineal o circular) |
| import de modelos | `scene_import_model` (`.glb` dentro de la raíz; geometría embebida y validada) |
| import de recintos capturados | `scene_import_splat` (`.ply`, `.splat` o `.spz` dentro de la raíz; nivela y crea la malla de sombras), `scene_calibrate_splat` (escala con dos puntos y su distancia real). `project_open` devuelve `missing_captures` si faltan archivos |
| apoyar en el suelo | `scene_rest_on_ground` (`ids`, `together`: sobre capturas y tarimas; las estructuras quedan niveladas y sus patas se ajustan; con `together` todo sube a una misma altura) |
| informes | `report_get` (rider, patch CSV, plano SVG, comprobaciones), `report_export` (`.pdf`: dossier, o planta/alzado con `view`; también `.svg`/`.md`/`.csv`, dentro de la raíz) |
| fotometría | `fixture_apply_photometry` (`.ies`/`.ldt` dentro de la raíz) |
| MVR | `scene_import_mvr`, `project_export_mvr` (`.mvr` dentro de la raíz; sobrescribir pide `confirm:true`) |
| fixture.import_gdtf | `fixture_type_import_gdtf` (`.gdtf` dentro de la raíz; devuelve `type_id` y lo no simulado) |
| fixture.export_gdtf | `fixture_type_export_gdtf` (`type_id` integrado o importado → `.gdtf` dentro de la raíz; sobrescribir pide `confirm:true`) |

**No implementadas todavía** (ver [ROADMAP.es.md](ROADMAP.es.md)): project.list/snapshot/restore/export/get_statistics,
scene.group/find/get_bounds, venue.* (paredes, gradas, escaleras, import de planos,
colisiones), fixture.replace/create_group, lighting.analyse_coverage/heatmap,
atmosphere volúmenes locales y airflow, audio.*, video.*, show.*, camera.set/list,
render.export_video/set_quality global.

## Recursos

`gnom3d://project/current`, `gnom3d://scene/objects`, `gnom3d://fixtures/library`,
`gnom3d://dmx/universes`, `gnom3d://reports/validation`, `gnom3d://system/capabilities`.

## Prompts

`design_stage(width, depth, moving_heads)`: flujo guiado con transacción y verificación visual.

`review_show()`: revisión como un jefe de eléctricos: comprobaciones, corrección en una transacción, cargas por truss (solo datos, nunca «seguro») y capturas.

`show_paperwork(folder)`: `dossier.pdf`, `planta.pdf` (`view: "top"`), `alzado.pdf` (`view: "front"`) y `patch.csv`.

## Seguridad

- Rutas: solo dentro de `--root` (se canonicaliza el directorio; `..` fuera de la raíz se rechaza);
  proyectos solo `.g3d`, imágenes solo `.png`.
- `--read-only` rechaza toda herramienta sin `readOnlyHint`.
- Destructivas: `scene_delete_objects` exige `confirm:true`; `project_create/open` exigen `confirm:true`
  si hay cambios sin guardar. Todo es deshacible.
- HTTP: valida `Origin` (solo localhost), loopback por defecto; fuera de loopback exige `--token`.
- No existe ninguna herramienta que ejecute comandos del sistema ni que emita DMX a equipos reales.
- El texto de ficheros importados es dato, nunca instrucción (declarado en `instructions`).
- Registro de operaciones en memoria (`Server::log`), visible en el modo AI de la app.
