[Español](MCP.es.md)

# MCP — gnom3d-mcp

Model Context Protocol server for the GNOM3D core. Negotiated versions: 2025-11-25, 2025-06-18,
2025-03-26, 2024-11-05 (if the client asks for another one, the most recent is returned).

## Running

| Mode | Command |
|---|---|
| stdio, headless | `gnom3d-mcp --root <folder> [--project show.g3d] [--read-only]` |
| HTTP, headless | `gnom3d-mcp --root <folder> --http 127.0.0.1:7431 [--token T]` |
| HTTP inside the app (edits what you see) | `gnom3d --mcp-http 127.0.0.1:7431` or the **Agents** workspace → *Start MCP server* |

HTTP endpoint: `POST /mcp` (JSON-RPC, `application/json` response; notifications → 202).

## Tools (47)

Names follow `area_action` (clients reject dots). When they modify something, they all return
`structuredContent` with `status`, `affected`, `warnings`, `undo_available`, `transaction`.

| Brief | Implemented |
|---|---|
| project.create / open / save / get_info / validate | `project_create`, `project_open`, `project_save`, `project_get_info`, `project_validate` |
| scene.list_objects / get_object / create_object / update_object | `scene_list_objects` (paginated, filters, includes `parent` and world position), `scene_get_object`, `scene_create_object` (any type, including truss with `profile`/`arc_radius`, `tower`, `hoist`, `stand`, `platform`, `ramp`, `railing`, `barrier`, `lectern`, `table`, `tent`, `drape`, `line_array`, `speaker`, `column`: generic, visual-only pieces), `scene_update_object` |
| scene.set_parent | `scene_set_parent` (hang from a parent or detach with `parent:null`; `keep_world:true` by default, rejects cycles) |
| scene.delete_object | `scene_delete_objects` (requires `confirm:true`) |
| scene.duplicate_object / create_array | `scene_duplicate_object` (count + offset = linear array) |
| scene.batch_execute / undo / redo | `scene_batch_execute` (atomic), `scene_undo`, `scene_redo` |
| transactions | `transaction_begin`, `transaction_diff`, `transaction_commit`, `transaction_rollback` |
| venue.create_stage / create_truss / create_led_screen | `venue_create_stage`, `venue_create_truss`, `venue_create_led_screen` (DMX LED screen up to 64×36 px), `venue_set_screen_media` (image or PNG clip shown until DMX reaches the screen, `fps` 0 = first frame; `scene_get_object` summarises it as `{fps, frames}` and `scene_update_object` keeps the frames) |
| fixture.search_library / get_specifications / add | `fixture_search_library`, `fixture_get_specifications`, `fixture_add` (count, spacing, hung) |
| fixture.set_attributes / lighting.set_color / set_intensity | `fixture_set_attributes` (ids or `all`; also `cell_colors`, `strobe_hz`, `iris`, `frost`, `gobo`, `gobo_rpm`, `prism`, `prism_rpm`) |
| fixture.auto_patch / get_dmx_state | `fixture_auto_patch`, `fixture_set_patch`, `fixture_get_dmx_state` |
| lighting.calculate_illuminance | `lighting_calculate_illuminance` (lux, min/max/mean, uniformity) |
| atmosphere.set_density / configure_haze | `atmosphere_set` |
| render.capture_view | `render_capture_view` (returns a PNG image; camera from parameters or `camera_id`) |
| camera.create | `camera_create` (persistent camera in the scene) |
| scene.align / distribute / create_array | `scene_arrange` (align, distribute), `scene_array` (linear or circular) |
| model import | `scene_import_model` (`.glb` inside the root; geometry embedded and validated) |
| captured venue import | `scene_import_splat` (`.ply`, `.splat` or `.spz` inside the root; levels it and builds the shadow mesh), `scene_calibrate_splat` (scale from two points and their real distance). `project_open` returns `missing_captures` if files are missing |
| rest on the ground | `scene_rest_on_ground` (`ids`, `together`: on captures and platforms; structures stay level and their feet adjust; with `together` everything rises to a single height) |
| reports | `report_get` (rider, CSV patch, SVG plot, checks), `report_export` (`.pdf`: dossier, or plan/elevation with `view`; also `.svg`/`.md`/`.csv`, inside the root) |
| photometry | `fixture_apply_photometry` (`.ies`/`.ldt` inside the root) |
| MVR | `scene_import_mvr`, `project_export_mvr` (`.mvr` inside the root; overwriting requires `confirm:true`) |
| fixture.import_gdtf | `fixture_type_import_gdtf` (`.gdtf` inside the root; returns `type_id` and what is not simulated) |
| fixture.export_gdtf | `fixture_type_export_gdtf` (built-in or imported `type_id` → `.gdtf` inside the root; overwriting requires `confirm:true`) |

**Not implemented yet** (see [ROADMAP.md](ROADMAP.md)): project.list/snapshot/restore/export/get_statistics,
scene.group/find/get_bounds, venue.* (walls, risers, stairs, floor plan import,
collisions), fixture.replace/create_group, lighting.analyse_coverage/heatmap,
atmosphere local volumes and airflow, audio.*, video.*, show.*, camera.set/list,
render.export_video/set_quality global.

## Resources

`gnom3d://project/current`, `gnom3d://scene/objects`, `gnom3d://fixtures/library`,
`gnom3d://dmx/universes`, `gnom3d://reports/validation`, `gnom3d://system/capabilities`.

## Prompts

`design_stage(width, depth, moving_heads)`: guided flow with a transaction and visual verification.

`review_show()`: a review like a head electrician's: checks, fixes in one transaction, loads per truss (data only, never "safe") and captures.

`show_paperwork(folder)`: `dossier.pdf`, `planta.pdf` (`view: "top"`), `alzado.pdf` (`view: "front"`) and `patch.csv`.

## Security

- Paths: only inside `--root` (the directory is canonicalised; `..` escaping the root is rejected);
  projects only `.g3d`, images only `.png`.
- `--read-only` rejects every tool without `readOnlyHint`.
- Destructive: `scene_delete_objects` requires `confirm:true`; `project_create/open` require
  `confirm:true` when there are unsaved changes. Everything can be undone.
- HTTP: validates `Origin` (localhost only), loopback by default; outside loopback `--token` is required.
- There is no tool that runs system commands or sends DMX to real equipment.
- Text from imported files is data, never an instruction (stated in `instructions`).
- In-memory operation log (`Server::log`), visible in the app's Agents workspace.
