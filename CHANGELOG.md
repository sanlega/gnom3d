[Español](CHANGELOG.es.md)

# Changelog

## 1.1.0 — 2026-12-21 — English and installers

- English interface (now the default), with Spanish available. The language follows the system's
  and can be changed in View › Language; reports and the CLI also come in both languages.
- Installers: a drag-to-Applications DMG for macOS (GNOM3D.app, with permission texts for LTC
  audio input and the local network) and a setup wizard for Windows (Start menu, optional desktop
  shortcut and `.g3d` association, uninstaller). The zip and tar.gz archives are still available.
- New app icon; on Windows and Linux the window and `gnom3d.exe` carry it too.
- Opened from Finder, a desktop launcher or a Start menu shortcut (which start in `/` or in the
  install folder), the MCP root is now `Documents/GNOM3D` instead of the whole disk or the
  program's folder.
- English user manual, README and docs, each with a Spanish version; the demo shows use English
  object names.

## 1.0.0 — 2026-12-21 — first stable release

Merges into `master` all the work from phases 0–9, the realistic and photorealistic render (R key),
gaussian splat venue captures and resting on uneven ground. Binaries for Windows, Linux and macOS.

- Haze in orthographic views (Top, Front, Side): each beam's cone is resolved from the point on the
  ray closest to the fixture; with the camera hundreds of metres away, 32-bit precision darkened
  the haze (−8 % at 500 m on Metal). Perspective views are unchanged.
- Photorealistic: orbiting the camera no longer leaves beam trails. The haze has its own history,
  short while the camera moves (it depends on the view direction, not on the surface behind), and
  the surface history is reprojected with bilinear interpolation.

- Fixed: the app showed the 3D views (main, "Realistic render" and Library) darker and more
  saturated than the exported image, because sRGB was decoded twice. They now match; anyone who
  had raised the exposure to compensate will have to lower it.
- Rest on the ground (`G` key, right click, Inspector, CLI `rest`, MCP `scene_rest_on_ground`): on
  a capture or a platform, structures stay level at the highest point and each foot drops to its
  own ground; subwoofers, wedges and barriers tilt with the slope, and each audience member stands
  where they should. "Rest together, at the same height" raises the whole rig to a single height, trusses and fixtures
  included.
- Captures are levelled by their plumb walls when there are any: a sloping square stays sloped.
- The audience is made of people with different clothes and poses, not blocks.
- Real venues as gaussian splats (`.ply`, `.splat`, `.spz`): on import the floor is levelled and
  the proxy mesh that casts shadows and cuts the beams is built. Fixtures and screens light the
  capture; "Venue light" sets how much house light there is. Scale from two points and their real
  distance, 90° turns, up to 8 crop zones and measuring on the capture itself. Captures are stored
  in `splats/` next to the project. CLI `import-splat`, MCP `scene_import_splat` and
  `scene_calibrate_splat`. With 308 lights at 1080p (RTX 4080 SUPER): 1.7 M splats, 6.7 ms of GPU;
  6.9 M, 19.7 ms.
- Professional photorealistic: hardware ray tracing (wgpu ray query on Vulkan, cached BLAS per mesh
  and TLAS per geometry change; `GNOM3D_SOFTWARE_RT=1` falls back to the software BVH). Light
  sampling with RIS over all fixtures and beam sampling with RIS and two shadows: from 7 to ~65
  samples/s at 1080p and ~100 at 1087×785 in the window (256 samples in about 2.5 s). Moving the
  camera reprojects each pixel's history instead of restarting, and the denoiser becomes a 5-pass
  variance-guided à-trous (normal, depth and surface type): clean from ~4 samples without darkening
  the image.
- Per-colour denoising (not just brightness: a red beam no longer bleeds into an equally bright
  green one), with variance and reference taken only from the same surface; LED screens filtered in
  their own plane and lenses left intact. When orbiting, the sky keeps little history (no beam
  trails). Leaving photorealistic frees its GPU buffers and structures; the HW mode no longer builds
  a CPU BVH or keeps vertex copies, and it reuses bind groups. `GNOM3D_SOFTWARE_RT=1` no longer
  requests ray queries when opening the device either. A deferred shadow of a fixture that has just
  moved or zoomed forces another frame to be drawn until it is up to date.
- Review fixes: deferred shadows and TAA jitter per drawn frame (they no longer go stale after
  editing), manual EV does not affect Auto, platform roughness is the same in both passes,
  "Denoise" repaints when toggled and the internal resolution is no longer applied twice.

- Render window, second pass: the free camera inherits target and framing when touched (also from
  Top/Front), "Same as viewport" uses the viewport's target, panning follows the target and
  dragging with any button orbits (wheel or Shift pans). Changing a setting shows immediately
  (before, it waited for another event), it does not draw before knowing its size, frees the GPU
  when closed by any route, and "Capture the show now" restarts even if it has finished.
  Auto-exposure compensation separated from the styles (`RenderOptions::ae_compensation_ev`), house
  light in lux, its own Work light, and sliders reset with a double click.
- Contrast applied to the already tone-mapped image (stepped curve around middle grey that keeps
  white): before, it multiplied the light before the curve and blew out the beams or greyed AgX.
- Photorealistic denoiser: it does not mix lenses or screens with surfaces, it blends in the visible
  domain (a firefly does not light its neighbourhood), it fades out continuously and the guide sample
  goes to the pixel centre; variance can no longer overflow.
- Realism: every light casts shadows (five map levels; the small ones are redrawn in turns and with
  a single sample), so walls no longer receive light that passes through scenery and audience (right
  wall 88 → 30, path tracing 25). Matte floor and scenery; dark platforms stay glossy.
- Document revisions are unique per document: opening another show no longer leaves the view or the
  render with the previous image. The viewport redraws when scrubbing a paused playback or when the
  console's last look is held, draws the last step of a movement and does not draw while minimised.
  The haze stops counting as animation once it reaches 1 % of its final level; the Library rotates
  at 30 fps.

- Realistic render window rebuilt (`apps/desktop/src/render_window.rs`): its own camera (follow the
  viewport, free with the mouse, or one of the show's cameras), lens in mm, manual or automatic
  exposure with compensation, camera styles, white balance, contrast, saturation, highlight curve,
  bloom, vignette, internal resolution, fps cap and "Save image…". It only draws when something
  changes.
- Photorealistic: refines a frozen copy of the scene (before, LED screen video, haze or DMX
  restarted it every frame and it never got past the first sample); 256 samples by default;
  edge-aware denoiser (normal and distance of the first hit, per-pixel variance) that fades out by
  itself on convergence (`RenderOptions::path_denoise`, `--no-denoise`).
- Renderer: `RenderOptions::look` (`Look`: white balance, contrast, saturation, vignette,
  auto-exposure compensation) applied before the curve; CLI `--white-balance`, `--contrast`,
  `--saturation`, `--vignette`, `--ae-comp`. Centre-weighted histogram auto-exposure (discards the
  darkest 40 % and the brightest 5 %) and adaptation by time, not by frame.
  `Renderer::read_output` reads the last frame without drawing it again.
- Desktop, power use: the app no longer repaints nonstop at the monitor's refresh rate (it set the
  window title every frame and that requested another one); with the show animated the viewport
  draws at 60 fps at most, and with a still scene it does not draw again.

- Renderer, CPU: `build()` is incremental (it reuses each object's instances as long as the object,
  its world matrix, its selection and its model do not change; only the changed ones are rewritten
  and the instance buffer is only uploaded if something changed), the camera only draws instances
  inside its frustum (shadows still see all of them) and an LED screen without pixels no longer
  allocates a dark texture every frame.
- Realistic render: PBR shading (GGX, Smith, Schlick Fresnel, energy-conserving diffuse) with per-surface roughness/metalness, sky/ground ambient with approximate specular (split-sum) and LED screens that light the scene as area lights (mean colour of their pixels, no shadows).
- Analysis render modes (`--mode lux_map|clay|wireframe|beams_only` in the CLI; selector in the
  desktop's realistic render window): false-colour illuminance map with a fixed scale from 10 to
  10 000 lx and a legend, grey Clay with light and shadows without haze, Wireframe over a dark fill
  (needs `POLYGON_MODE_LINE`; without it, it falls back to work shading) and Beams only and lenses
  on black.
- Realistic render: TAA (Halton jitter, reprojected history with neighbourhood clamp in YCoCg, reset
  on camera cuts and resizes) that also accumulates the haze over time, so the volume uses half the
  samples per frame with less noise; selectable tonemapper (`ToneMapper`: ACES, AgX, Khronos PBR
  Neutral, Neutral by default), triangular dither before 8-bit sRGB and optional auto-exposure
  (`RenderOptions::auto_exposure`, off by default). Still captures accumulate 16 jittered frames.
  CLI: `--tonemap`, `--auto-exposure`, `--no-taa`; realistic render window: tone selector and
  "Auto exposure".
- Realistic mode: screen-space global illumination (`screen_space.rs`, `screen_space.wgsl`). GTAO on
  the ambient term (fixtures are not occluded), single-step diffuse bounce (the floor's hot spot
  tints what is near it) and reflections on the floor, dark platforms and metals. Half resolution
  and bilateral filter, ~0.4 ms of GPU at 1080p on the Tomorrowland show; enabled in Medium or higher
  (`RenderOptions::{ssao, ssgi, ssr}` to turn them off). The depth prepass writes a small G-buffer
  (normal, albedo, roughness); Work mode is unchanged.
- Photorealistic render with progressive path tracing (`RenderMode::PathTraced`): compute shader with
  a two-level BVH built on the CPU, direct light from the photometric fixtures and LED screens,
  bounces, single-scattering haze and accumulation that restarts when the camera, scene or options
  change. CLI: `gnom3d-cli render … --mode path_traced --spp N` (256 by default); desktop:
  "Photorealistic" button in the render window (cap of 1024 samples). Limits in `FEATURES.md`.
- Realistic mode shadows: shadow atlas with a budget per quality (Medium: 112 maps in 46 MB, tiles
  from 1024 to 128 px) for the most important lights (intensity × screen coverage ÷ distance, with
  hysteresis) instead of the scene's first 48; a map is only redrawn if its light or the casters in
  its frustum changed; PCSS filter (penumbra from the lens radius, 8 rotated taps) with a
  slope-scaled bias instead of the fixed 3 cm offset; fixture bodies cast shadows as their bounding
  box (except for the light coming out of them); caster culling uses a grid in plan.
- Generic scenery, rigging and sound (parametric, no brands and no invented weights): triangular,
  flat and tube truss, curved truss and circles (`arc_radius`); ground support tower with sleeve
  block, chain hoist, tripod stand; modular platform (skirt, wheels), ramp, railing, crowd barrier,
  lectern, table, tent; drapes (pleated, plain/cyclorama, string curtain, scrim); line array,
  subwoofer, monitor and speaker; column. In the Library, Inspector, MCP, reports (Rigging, Scenery
  and Sound families), plots and MVR. The theatre, club, arena and outdoor templates use them, and
  `tools/showcase/festival.py` builds a festival with all of them (`shows/festival.g3d`).
- MCP `project_get_info`: `counts` counts every object type.
- Cleaner left panel: without the cloud of structure buttons (they are in the Library, Structures
  filter); "Save camera from this view" moves to the View menu.
- Showcase `tools/showcase/tomorrowland.py`: an approximation of the Tomorrowland 2026 MainStage
  (140 × 43 m, 232 speakers, the 307 documented Ayrton fixtures with substitutes from the library),
  with cited sources and estimates marked. Its LED arches are split into several screens (~4 px/m)
  and show a single continuous panorama.
- LED screens: the housing sits 6 cm behind the emissive face; at 3 mm they flickered (z-fighting)
  when viewed from more than ~50 m.

- Performance: the stadium show (407 fixtures, 1101 beams, live DMX) goes from 8–12 fps to 100–240
  fps in the app. Half-resolution volume with bilateral upscale, adaptive samples per beam segment,
  local haze evaluated only where the ray crosses it, shadows without fixture bodies and with
  frustum culling, depth prepass, culling of cones passing behind the camera, and repainting on
  every vsync (before, it was stuck at ~30 fps). Same image (mean brightness 140.48 → 140.55).
- `gnom3d-cli bench --show <file.g3d> [--camera NAME] [--out PNG]`: benchmark of a real show with
  GPU time per pass; `GNOM3D_PROFILE=1` (or `=gpu`) on the desktop prints fps and per-stage times.

- Real fixture library: 479 types from 98 brands (Clay Paky, Robe, Martin, ARRI, Chauvet, Shehds…)
  converted from Open Fixture Library (MIT) with their DMX modes, colour wheels, gobos, prisms and
  pixel cells. Brand selector in the Library. No lasers, smoke or pyrotechnics.
- 3D models per family: 11 detailed, lightweight models (spot, beam, LED wash, moving bar, LED PAR,
  PAR64, LED bar, panel, blinder, strobe, profile) that stretch to each fixture's size; the LED cells
  on the face are generated per fixture (rings, grid or line) and follow the DMX pixel mapping.
- Amber, Lime and UV channels (approximate tint), also in GDTF (`ColorAdd_RY/GY/UV`).
- Reports: colour per fixture type (same colour and letter in equipment, patch and plots); Dossier
  redesigned with cover, table of contents, numbered sections, totals, channel bar per universe and
  truss load table; own logo on the cover, headers and title block (**File › Report logo…**,
  `gnom3d-cli logo`).
- Final PDF reports: `dossier.pdf` (A4: summary, equipment, patch per universe, checks, and the
  plots in A3), `planta.pdf` and `alzado.pdf` (A3 at a standard scale, legend with a letter per
  type, title block) and `patch.csv` for Excel in Spanish (`;`, BOM, universe and channel in
  separate columns). They replace `rider.md`/`plot.svg`/`elevation.svg` in the CLI, the desktop and
  `show_paperwork`.
- Performance: each beam's peak intensity is cached per angle (bit-for-bit identical); with 1000
  lights in Medium, from 11.5 to 7.1 ms per frame and from 5.6 to 1.4 ms of CPU.
- ARCHITECTURE.md: real crate graph and module table.
- LED screens with content: an image or a PNG clip (looping at N fps) shown until DMX reaches the
  screen. Stored in the `.g3d` (max. 24 MiB). Inspector › **Content** and MCP `venue_set_screen_media`.
- Reports: front elevation (`elevation.svg`) in addition to the plan; **File › Export reports…** on
  the desktop; the checks give the hung load on each truss (kg and kg/m, to compare with the
  manufacturer's table) and warn about unpatched LED screens and machines. MCP: `report_get`
  `elevation_svg`, `report_export` with `view`, and the prompts `review_show` and `show_paperwork`.
- Review fixes: drawing the atmosphere panel no longer clips a wind or density set over MCP; opening
  another show over MCP clears the selection; mDNS ignores loopback, unspecified and multicast IPs;
  complete counts in MCP and `gnom3d-cli info`.
- Show audio: a WAV track that plays in sync with the open DMX recording (the audio keeps time) or
  with the incoming timecode (Art-Net, MIDI or LTC), with a start point and jumps.
- Low fog and wind: a machine can be a low fog machine (dense floor-level layer that does not fill
  the room), and the atmosphere has wind (X/Z in m/s) that carries the plumes. Estimated constants.
  A `.g3d` with an invalid atmosphere (non-finite density, excessive wind) no longer opens silently.
- Nodes: **Find DMX-GNOME via mDNS** finds nodes advertising `_dmxgnome._tcp` (name, IP and
  firmware version), even if they do not answer ArtPoll. Query only; it never configures the node.
- Truss corner: generic junction block (~290 mm) for corners, T and cross joints. Truss ends snap
  to its faces when dragged. It appears in the rider and the plot, and in MVR as a short truss.
- Review fixes:
  - Safety: a haze machine's DMX channel always outputs 0, even if a fixture is patched on top of it. `gnom3d-cli artnet-test` can
    no longer switch on a real machine.
  - The haze machine keeps being simulated until it reaches its final level (before, it froze too
    early at high refresh rates, and with low outputs it did not even start).
  - Lights covering the whole screen are no longer copied into every tile. A large capture with many
    wide lights can no longer exceed the GPU's memory limit.
  - Array-copying or duplicating a haze machine over MCP no longer repeats its DMX address.
  - When another project is opened, its machines start without haze.
  - The patch sheet includes the haze machines.
  - Layers: names with control characters are rejected. The layer list has its own scrolling.
    Selecting a layer leaves out hidden and locked objects. `scene_list_objects` returns the layer.
  - A `.g3d` saved with control characters in a layer still opens (they are stripped on load).
  - Opening or creating another show over MCP also resets the haze machines.
- Layers: every object can go on a layer (Inspector and MCP). The explorer groups layers to select,
  hide or lock all their objects at once. MVR layers are kept on import and written on export.
- Haze machine: object with manual output or through a DMX channel. While running, it gradually
  fills the room and forms a plume in front of it; when stopped, the haze dissipates. The rates are
  estimated. It appears in the rider and the plot.
- Performance: screen-tile light culling. Each pixel only computes the lights whose cone (clipped
  at the floor) covers its tile; with 1000 lights at 1080p, from 23.5 to 11.4 ms per frame.
- Review fixes:
  - GDTF: only the gobo wheel images are decoded (up to 16, each file once, at most 1024 px per
    side), and in an MVR only for the first 32 GDTF files.
  - Aligning with a locked parent moves its children again.
  - If a `.g3d` cannot be opened, the fixture types of the open show stay as they were.
  - Function tables from old projects are migrated (the first range now starts at 0) instead of
    preventing the project from opening.
  - `fixture_get_specifications` no longer dumps gobo pixels to the agent.
  - Opening a `.g3d` applies the same limits as the commands: audience, haze, fixture patch (a
    0 address no longer breaks decoding) and hierarchies deeper than 64 levels.
  - Hierarchy transforms are no longer recursive.
  - Aligning or distributing a parent together with its child moves the child only once.
  - In single-cell mode, bars forget their per-cell colours.
  - CMY with a colour wheel no longer applies the colour twice.
  - More local haze density never looks darker.
  - Art-Net nodes are stored with the sender's real IP.
  - MVR: large `.glb` files are skipped instead of cancelling the import, each model is read once
    and the truss is centred on its model.
  - GDTF: a function table always starts at DMX 0, and a strobe of 1 Hz or less survives export.
- Image gobos: when a GDTF is imported, the images of its gobo wheel (`wheels/*.png`) are read and
  projected on surfaces and in the haze (64 × 64, greyscale; up to 16 per type and 32 per scene).
- Local haze: the "Local haze" object (`haze_volume`) adds haze density in a box with soft edges,
  added to the general haze; up to 8 are visible at once. Its outline is drawn in the viewport.
- Audience: the "Audience" object (`audience`) fills an area with standing people of varied
  heights and clothing (up to 2000 people), to judge scale and light on the crowd. Visual only: it
  is not included in reports or MVR.
- MVR with dimensions: on export, every truss, stage, block, staircase and screen carries a `.glb`
  box with its size (`<Geometry3D>`); on import, the truss takes its length and objects their size,
  instead of a fixed 4 m and 1 m.
- GDTF export: `gnom3d-cli export-gdtf <type> <file.gdtf> [--project show.g3d]` and the MCP tool
  `fixture_type_export_gdtf` write a GDTF 1.2 with modes, channels, function tables, wheels and
  beam data. GDTF import also reads `Iris` and linear `Gobo1Rotate`.
- GDTF: shutter/strobe (`Shutter1`), gobo (`Gobo1`, with rotation from `Gobo1SelectSpin`) and prism
  (`Prism1`, with rotation from `Prism1Rotate`) are read from their function table (`ChannelFunction`
  and `ChannelSet`) instead of being left unsimulated. Gobos use the slot number with GNOM3D's
  generic gobos; the GDTF images are not used.
- MIDI timecode (MTC) and LTC audio: passive reception of MTC (*quarter-frame* `0xF1` messages with
  a 2-frame offset and *full-frame* SysEx `F0 7F … 01 01 … F7`, via `midir`) and of SMPTE LTC from
  an audio input (biphase-mark, 80-bit frame with `0x3FFD` sync word and support for
  24/25/29.97 DF/30 fps, via `cpal`). The three sources feed the same status bar indicator with
  their source (`TC Art-Net`, `TC MIDI`, `TC LTC`). New **Timecode** section in **Live** with a
  source selector (`Art-Net` by default, `MIDI`, `LTC` and `None`), a list of MIDI ports / audio
  inputs (only opened when a device is chosen), the current reading and clear warnings if there are
  no devices or permissions. `.g3drec` recordings still store only DMX (no timecode).
- Multi-pixel fixtures (Phase 3): support for fixtures with `N` separately addressable RGB/RGBW
  cells (`CellRed`/`CellGreen`/`CellBlue`/`CellWhite`, with a validation limit of 128 cells and
  `cell_colors` with `serde(default)`, compatible with earlier `.g3d` files). New estimated generic
  type `LED Pixel Bar RGBW 1 m (8 cells)` (`generic.pixelbar`, 32-, 33- and 5-channel modes) and
  36- and 37-channel pixel modes in `LED Batten RGB 1 m (12 cells)` (`generic.ledbar`). Each cell
  is drawn as its own emissive segment and emits its own light while conserving the total flux
  (grouped into 16 emitters if an imported type exceeds 16 cells).
- DMX LED screen (Phase 7): new `led_screen` scene object with width/height in metres and a bounded
  pixel grid (up to `64×36`). It receives RGB per pixel in row order starting from its DMX address,
  jumping automatically to consecutive universes (`170` pixels per universe without splitting
  pixels, channels 511–512 left free). It is drawn as a textured emissive plane on a dark housing,
  uploading the sRGB RGBA8 texture to the GPU only when the pixels change. Integrated into the add
  buttons and the Library, the Inspector (size, resolution and patch), the Patch panel, conflict
  detection, reports (`gnom3d-reports`), `gnom3d-cli artnet-test` and MCP
  (`venue_create_led_screen`, `scene_create_object`/`scene_update_object`, 42 tools).
- Subtractive colour and colour wheels: new attributes `Cyan`, `Magenta`, `Yellow`, `Cto` (linear
  mix towards warm white ~3200 K) and `ColorWheel` (discrete slots validated by DMX range and linear
  sRGB colour, no split colours or continuous rotation). Two new estimated generic types in the
  library: `CMY Moving Spot (600 W class)` (CMY + CTO) and `Discharge Moving Spot, Colour Wheel
  (250 W class)` (8-slot wheel). The GDTF importer maps `ColorSub_C`/`M`/`Y`, `CTO` and `Color1`,
  converting each slot's CIE xyY to linear sRGB.
- Object hierarchies (parent/child): any object can hang from another (`parent`, compatible with
  earlier `.g3d` files) so that fixtures hung on a truss move and rotate with it. `SetParent`
  command with undo and cycle protection; deleting a parent keeps its children's world position and
  undo restores the link. Templates hang their fixtures on the matching trusses, the explorer shows
  children indented under their parent, the Inspector adds the "Hang from" selector and MCP exposes
  `scene_set_parent` (and `parent`/`world_position` in listings).
- DMX input: several sources on the same universe are merged HTP (by default) or LTP, always within
  the highest priority; at most 8 sources per universe. On signal loss the last look is held, just
  like a DMX-GNOME node; "Release the last look" returns to the show's state.
- Club, arena and outdoor templates (File menu, `gnom3d-cli new --template`, MCP), with ground
  support: truss towers with a header and side towers with washes.
- Runtime fixture type registry: imported types travel inside the `.g3d` (`SetFixtureType` command,
  with undo) and are validated as untrusted data.
- GDTF: reader (`gnom3d-gdtf`) and import of real fixtures from the Library ("Import GDTF…"),
  `gnom3d-cli import-gdtf` and the MCP tool `fixture_type_import_gdtf`. Pan, tilt, dimmer, RGB(W),
  zoom and frost are simulated; other channels keep their address and a warning is given.
- DMX session recording: "Record" in Live stores what arrives from the network (`.g3drec`, changes
  only) and "Open recording…" plays it back with a time bar, without a console.
- Timecode: GNOM3D shows the console's ArtTimeCode in the status bar; the CLI test sender sends it
  at 25 fps.
- MVR: import and export (File, `gnom3d-cli import-mvr`/`export-mvr`, MCP `scene_import_mvr` and
  `project_export_mvr`). GDTF files included in an MVR are imported as types.
- Distribution: release workflow for Windows, Linux and macOS when a `v*` tag is published (archives
  with a SHA-256 checksum) and benchmark scripts (`scripts/bench.ps1`, `scripts/bench.sh`).
- Measured beam: a manufacturer's IES or LDT file replaces the generic beam curve in the render and
  in the lux calculation (Inspector "Apply IES/LDT photometry…", `gnom3d-cli apply-ies`, MCP
  `fixture_apply_photometry`). Zoom, frost and iris scale it; the derived type travels in the `.g3d`.
- Nodes: "Find nodes" in Live lists the Art-Net nodes that answer ArtPoll and marks the DMX-GNOME
  ones; "Read status" shows their mode, universe, merge, sources and destination
  (`GET /api/status`). Read-only: the node's configuration is changed on its own web page ("Open its
  web page").
- Reports: MCP `report_get` and `report_export`; `gnom3d-cli report` generates a rider (Markdown), a patch sheet (CSV) and a plan (SVG).
- Measured photometry (`gnom3d_core::ies`): readers for IESNA LM-63 (`.ies`, 1986 without header,
  1991, 1995 and 2002; type C, `TILT=NONE`) and EULUMDAT (`.ldt`, `Isym` 0–4) with strict
  validation of untrusted input, axial profile, beam/field angles (50 % / 10 %) and total lumen
  integration.

## 0.4.0 — 2026-12-15 — optics (Phase 3, part 1)

- Strobe, iris, frost, gobos with rotation and a 3-facet prism, drawn on surfaces and in the beams
  inside the haze. The 5 gobos are procedural (no images to license). Frost widens the beam while
  conserving lumens and softens the edges; the iris narrows it without brightening the centre. The
  optics values of the generic types are estimates, like the rest of their data.
- "Extended" DMX modes for the spot (16 channels), beam (12) and wash (12, with frost); the
  external console drives the optics. Mode selector in the Inspector. Channel convention documented
  in `dmx.rs`.
- Inspector: Optics section; colour swatches on their own row so the panel does not widen.
- MCP: `fixture_set_attributes` accepts `strobe_hz`, `iris`, `frost`, `gobo`, `gobo_rpm`, `prism`,
  `prism_rpm`.

## 0.3.0 — 2026-12-15 — usability and editor (Phase 2, part 1)

- GNOM3D is a visualiser: DMX comes from outside. sACN (E1.31) input next to Art-Net, both
  listening from start-up (receive only). sACN over unicast or multicast (joins the groups of the
  patched universes), honours Stream_Terminated and ignores preview data. If two sources send to
  the same universe, the higher priority wins (Art-Net = 100); a source that is silent for 2.5 s
  stops sending. New Live workspace (key 2) with inputs and status per universe; SACN IN /
  ART-NET IN badges in the status bar. `gnom3d-cli artnet-test --sacn` sends sACN.
- Console-style programming removed: no cues, GO or Lights panel (and no `cue_record`/`cue_go` in
  MCP: 34 tools). Projects saved with cues still open. Manual fixture adjustment stays in the
  Inspector, now with colour swatches.

- Interface rebuilt with the DMX-GNOME visual system (`theme.rs` + the STYLE.md guide): near-black
  background, neutral greys and orange only for what is active; the whole interface in Spanish.
  Top bar with menus, workspaces (1–4), project name and SIMULATION badge; Inspector with
  collapsible sections and values in % and units; patch panel with a DMX monitor in 000–255;
  coloured status bar. Shortcuts are no longer blocked after pressing a button (only while
  typing); Esc closes the Library, which can now be moved and resized (before, it grew by itself
  until it filled the screen).

- Library (L key): window with real 3D thumbnails of each fixture, structure and imported model,
  a rotating 3D preview with the beam in haze, specifications and one main action: "Add to scene"
  or "Hang on <truss>", which fills the truss's next free 60 cm slot.
- Viewport: 12 lux house light with a soft outline and a dark bluish-grey background; truss, stage
  and fixture bodies read without washing out the beams.
- Scene explorer grouped by type (collapsible, with a counter, "Select the N" and search).
- Bloom: bright lenses produce a soft glow (HDR mip chain with Karis weighting so that a very
  intense emitter does not veil the image).
- Work light: now a real white downlight over the stage (physical falloff, no glow in the haze)
  instead of an ambient light that washed out the whole scene and killed the beams.
- Desktop: viewport toolbar, "?" help, context menu, Ctrl+A, lighting panel for the selection or
  all fixtures (dimmer, zoom, pan, tilt, colour, presets), editing one fixture applied to the whole
  selection, measuring tool (M).
- Editor: align/distribute, linear and circular arrays, stairs and risers (`steps`), walls,
  magnetic truss end snapping, theatre template.
- MCP: `scene_arrange`, `scene_array`, `theatre` template (34 tools).

## 0.2.0 — 2026-12-15 — end of Phase 1

- GLB import (`gnom3d_core::model`): node hierarchy with baked transforms, normals generated if
  missing, index and size validation (2 M triangles max.), mesh embedded in the `.g3d` and
  deduplicated by content. Drawn instanced per asset.
- Cameras as scene objects; "look through camera" on the desktop.
- Desktop: multiple selection (Ctrl+click) and box selection, move (W) and rotate (E) gizmos over
  the whole selection with snap (Ctrl), File → Import GLB, autosave every 60 s with recovery on
  start-up.
- MCP: `scene_import_model`, `camera_create`, `render_capture_view` with `camera_id` (32 tools).

## 0.1.0 — 2026-12-15 — first vertical slice

- `gnom3d-core` core: scene with stable ids, Command Bus with inverses (undo/redo, atomic batches,
  gestures), estimated generic library, DMX (patch, conflicts, 16-bit mapping), photometry (cd from
  lm, lux), articulated geometry, pan/tilt speed simulation, `.g3d`.
- GNOM3D Engine (`gnom3d-renderer`, wgpu 30): instanced forward HDR, volumetric beams by analytic
  cone, ACES, 5 graphics profiles, headless capture.
- `gnom3d-artnet`: ArtDmx reception and test sender.
- `gnom3d-mcp`: 30 tools, 6 resources, 1 prompt, transactions, stdio and Streamable HTTP.
- `gnom3d` (desktop) and `gnom3d-cli` (new/info/validate/render/bench/artnet-test).
