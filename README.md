<p align="center">
  <img src="assets/wordmark.svg" alt="GNOM3D — Stage lighting design & visualization" width="520">
</p>

<p align="center">
  <b>Design, visualize and document live shows in 3D — native, fast and fully offline.</b><br>
  A lighting visualizer written in Rust: build the venue, rig real fixtures, watch your console drive them
  over Art-Net or sACN, render photorealistic previews and print the paperwork.
</p>

<p align="center">
  <a href="https://github.com/sanlega/gnom3d/releases/latest"><img alt="Latest release" src="https://img.shields.io/badge/release-v1.0.0-eb601a"></a>
  <img alt="Platforms" src="https://img.shields.io/badge/platforms-Windows%20·%20macOS%20·%20Linux-1a1a1d">
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.90%2B-1a1a1d?logo=rust">
  <a href="#license"><img alt="License" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-1a1a1d"></a>
</p>

<p align="center">
  <b>English</b> · <a href="README.es.md">Español</a>
</p>

<p align="center">
  <img src="docs/images/hero-photorealistic.jpg" alt="An outdoor festival stage rendered in GNOM3D's Photorealistic mode: moving heads, washes and spots cutting through haze above a crowd" width="100%">
  <br><sub>A festival site from <code>shows/festival.g3d</code>, rendered with the built-in path tracer (256 samples, 1920 × 1080).</sub>
</p>

---

GNOM3D is part of the **DMX-GNOME** ecosystem. It is a **visualizer, not a console**: DMX comes from outside
(your lighting desk, DMX-GNOME or any Art-Net / sACN source) and GNOM3D shows what the rig would do, in real time.
Everything runs locally on your machine. Connecting an AI agent through the built-in
[Model Context Protocol](https://modelcontextprotocol.io) server is optional.

## Contents

- [Highlights](#highlights)
- [Screenshots](#screenshots)
- [Download](#download)
- [Getting started](#getting-started)
- [Rendering](#rendering)
- [Live input](#live-input)
- [Reports and paperwork](#reports-and-paperwork)
- [AI agents (MCP)](#ai-agents-mcp)
- [Command line](#command-line)
- [Building from source](#building-from-source)
- [Language](#language)
- [Safety](#safety)
- [Documentation](#documentation)
- [Project layout](#project-layout)
- [License](#license)

## Highlights

**Build the venue**
- Stages, trusses (box, triangular, flat, tube, curved and circles) with magnetic end snapping and truss corners,
  ground-support towers, chain hoists, stairs, risers, walls, ramps, railings, crowd barriers, drapes, line arrays
  and speakers, tents and more — all parametric.
- Venue templates (concert, theatre, club, arena, outdoor), layers, parent/child hierarchies (hang fixtures on a
  truss and move them together), align, distribute, linear and circular arrays, numeric editing in m/cm/mm/ft/in,
  undo/redo for everything, autosave with recovery.
- Import **GLB** models, **MVR** scenes and **gaussian-splat captures** of real places (`.ply`, `.splat`, `.spz`):
  fixtures light them and their proxy mesh casts shadows. Objects can rest on uneven ground.
- A standing **audience** of up to 2,000 people with varied heights, poses and clothing.

**Rig real fixtures**
- A library of **479 real fixture types from 98 brands** (from the [Open Fixture Library](https://open-fixture-library.org)),
  plus estimated generic types, with 3D previews and spec sheets. Hang them on a truss in one click.
- **GDTF** import and export, **IES / LDT** measured photometry, DMX modes, 16-bit pan/tilt, colour wheels, CMY, CTO,
  gobos (procedural and GDTF images), prisms, iris, frost, strobe, multi-pixel bars and DMX-driven **LED screens**
  that can also play images and clips.
- Real photometry: candela derived from lumens, flux preserved when zooming, inverse-square law, lux calculation and a
  **lux map** render mode. Estimated data is always labelled as such.

**See it**
- A native wgpu engine with volumetric beams (analytic ray–cone intersection, single scattering, Beer–Lambert,
  Henyey–Greenstein), shadows that also carve the haze, HDR bloom, TAA and selectable tone mappers.
- A **realistic render window** (press <kbd>R</kbd>) with six modes, including a progressive **path tracer** that
  uses hardware ray tracing where the GPU supports it (NVIDIA, AMD, Apple Silicon) and a software BVH elsewhere.
- Global haze, local haze volumes, haze machines that fill the room over time, low fog and wind.

**Run it live and document it**
- Art-Net and sACN input from launch (receive only), HTP/LTP merge, sACN priorities, hold-last-look on signal loss,
  DMX recording and playback, Art-Net / MIDI / LTC timecode and show audio in sync.
- A print-ready **PDF dossier** with equipment, DMX patch sheet, checks, A3 lighting plan and front elevation, your logo,
  plus an Excel-friendly patch CSV.
- An **MCP server with 47 tools** so an AI agent can build, inspect, light, render and document a show.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/ui-design.jpg" alt="Design workspace with the scene tree, viewport and inspector"><br><sub><b>Design</b> — scene tree, viewport and inspector.</sub></td>
    <td width="50%"><img src="docs/images/ui-render-window.jpg" alt="Realistic render window with viewpoint, exposure, colour and lens controls"><br><sub><b>Realistic render</b> (<kbd>R</kbd>) — exposure, white balance, looks and lens effects.</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/ui-library.jpg" alt="Library window with 3D fixture cards and a rotating preview"><br><sub><b>Library</b> (<kbd>L</kbd>) — fixtures, structures and models with 3D previews.</sub></td>
    <td width="50%"><img src="docs/images/ui-patch.jpg" alt="Patch workspace with the fixture list, addresses and a DMX monitor"><br><sub><b>Patch</b> — addresses, auto-patch, overlap checks and DMX monitor.</sub></td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/images/ui-live.jpg" alt="Live workspace with Art-Net and sACN inputs, timecode, recording, merge and universes"><br><sub><b>Live</b> — inputs, timecode, recording, merge, nodes and the state of every universe.</sub></td>
  </tr>
</table>

## Download

Pre-built binaries for every release are on the [Releases page](https://github.com/sanlega/gnom3d/releases/latest):

| Platform | File | Notes |
|---|---|---|
| Windows 10/11 (x86_64) | `gnom3d-v1.0.0-windows-x86_64.zip` | Unzip and run `gnom3d.exe`. SmartScreen may warn about an unsigned app: *More info › Run anyway*. |
| macOS 13+ (Apple Silicon) | `gnom3d-v1.0.0-macos-aarch64.tar.gz` | The binaries are not notarized: after extracting, run `xattr -dr com.apple.quarantine gnom3d-*` once. |
| Linux (x86_64) | `gnom3d-v1.0.0-linux-x86_64.tar.gz` | glibc 2.35 or newer (Ubuntu 22.04+, Debian 12+, Fedora 36+). Needs Vulkan drivers and ALSA. |

Each archive contains the three programs — `gnom3d` (desktop app), `gnom3d-cli` (command line) and `gnom3d-mcp`
(MCP server) — plus the README and licences. Verify downloads with `SHA256SUMS.txt`:

```sh
shasum -a 256 -c SHA256SUMS.txt --ignore-missing      # macOS
sha256sum -c SHA256SUMS.txt --ignore-missing          # Linux
```

```powershell
Get-FileHash .\gnom3d-v1.0.0-windows-x86_64.zip -Algorithm SHA256   # Windows: compare with SHA256SUMS.txt
```

## Getting started

1. Launch `gnom3d`. It opens a concert template, or pass a show: `gnom3d shows/festival.g3d`.
2. Press <kbd>L</kbd> to open the **Library** and add fixtures, structures or models. Select a truss first to hang
   fixtures on it.
3. Move things with the mouse; set exact values in the **Inspector** on the right.
4. Switch to **Patch** (<kbd>3</kbd>) and press **Patch the missing ones**.
5. Point your console at this computer over Art-Net or sACN and open **Live** (<kbd>2</kbd>) to see the rig follow it.
6. Press <kbd>R</kbd> for the realistic render, then **File › Export reports…** for the paperwork.

| Shortcut | Action | Shortcut | Action |
|---|---|---|---|
| Click / Ctrl+click | Select / add to selection | <kbd>W</kbd> / <kbd>E</kbd> | Move / rotate gizmo |
| Drag empty space | Box select | <kbd>G</kbd> | Rest on the ground |
| Drag + Shift / Ctrl | Change height / snap to a 25 cm grid | <kbd>M</kbd> | Measure |
| Right drag | Orbit | <kbd>F</kbd> | Frame all |
| Middle or Shift+right drag | Pan | <kbd>L</kbd> / <kbd>R</kbd> | Library / realistic render |
| Wheel | Zoom | <kbd>1</kbd>–<kbd>4</kbd> | Design / Live / Patch / Agents |

The full [user manual](docs/MANUAL.md) covers every panel and option.

## Rendering

<p align="center">
  <img src="docs/images/render-modes.jpg" alt="The same festival rendered in six modes: Photorealistic, Realistic, Lux, Clay, Beams and Wireframe" width="100%">
</p>

| Mode | What it is for |
|---|---|
| **Photorealistic** | Progressive path tracing with global illumination, soft shadows and haze. Uses hardware ray tracing where available; a denoiser keeps it clean while you orbit. |
| **Realistic** | The real-time look: HDR forward renderer with volumetric beams, shadows, screen-space AO/GI/reflections, bloom and TAA. |
| **Lux** | Illuminance on every surface from the show's lights, with shadows and gobos, on a fixed 10–10 000 lx scale. |
| **Clay** | Neutral materials to judge light and shadow without colour. |
| **Beams** | Only the beams in the haze, to read positions and focus. |
| **Wireframe** | The structure, for checking geometry and clearances. |

The viewport also has a fast **work mode** with a work light that ignores the haze and the DMX. Graphics profiles go
from *Lowest* to *Ultra*; on a desktop GPU the renderer handles 1,000 lights at 1080p in about 7 ms
(see [PERFORMANCE.md](PERFORMANCE.md)).

## Live input

GNOM3D listens for **Art-Net** (UDP 6454) and **sACN / E1.31** (UDP 5568, unicast and multicast) from the moment it
starts, and maps every universe onto the patched rig.

- Several sources per universe merge HTP or LTP; sACN priorities win, Art-Net counts as priority 100.
- When the network stops sending, the last look stays — like a DMX-GNOME node — until you release it.
- Record a session with the console (`.g3drec`) and play it back later without it, optionally with a WAV track.
- Incoming timecode (Art-Net, MIDI MTC, SMPTE LTC) is shown in the status bar.
- Art-Net nodes (ArtPoll) and DMX-GNOME nodes (mDNS) are discovered read-only.
- No console at hand? `gnom3d-cli artnet-test show.g3d` (or `--sacn`) plays a test pattern into the app.

## Reports and paperwork

<p align="center">
  <img src="docs/images/report-dossier.jpg" alt="Four pages of the PDF dossier: cover with summary, equipment list, scenery list and DMX patch sheet" width="100%">
</p>

**File › Export reports…** (or `gnom3d-cli report show.g3d out/`) writes:

- `dossier.pdf` — A4 lighting dossier: cover with a summary and contents, equipment and scenery lists, DMX patch sheet
  per universe, checks (overlaps, unpatched fixtures, hung load per truss), colour per fixture type and your own logo.
- `planta.pdf` and `alzado.pdf` — A3 lighting plan and front elevation at a standard scale, with legend and title block.
- `patch.csv` — the patch sheet for spreadsheets (comma-separated in English, semicolon-separated in Spanish).
- A Markdown technical rider and SVG drawings are available too (CLI and MCP).

<p align="center">
  <img src="docs/images/report-plan.jpg" alt="A3 front elevation of the festival with fixture symbols, legend, heights and title block" width="80%">
</p>

## AI agents (MCP)

The `gnom3d-mcp` server exposes **47 tools**, resources and prompts so an AI agent can create projects, build venues,
add and patch fixtures, set looks, calculate lux, capture renders and export reports. It runs headless (stdio or HTTP)
or inside the desktop app, where the agent edits the show you are looking at.

```sh
# Inside the running app: Agents workspace › Start MCP server, or start it with the app
gnom3d shows/festival.g3d --mcp-http 127.0.0.1:7431
claude mcp add --transport http gnom3d http://127.0.0.1:7431/mcp

# Headless, over stdio
claude mcp add gnom3d -- /path/to/gnom3d-mcp --root /path/to/shows
```

Paths are confined to a root folder, deletions need `confirm: true`, every change is undoable and grouped in
transactions, and HTTP only listens on loopback unless you set a token. Details in [MCP.md](MCP.md).

## Command line

`gnom3d-cli` does everything that doesn't need a window:

| Command | Purpose |
|---|---|
| `new <show.g3d> [--template concert\|theatre\|club\|arena\|outdoor] [--fixtures N]` | Create a show |
| `info` / `validate <show.g3d>` | Summary / consistency checks |
| `render <show.g3d> <out.png> [--mode path_traced\|realistic\|lux_map\|clay\|wireframe\|beams_only] [--spp N]` | Render an image |
| `report <show.g3d> <out_dir>` | PDF dossier, plan, elevation and patch CSV |
| `import-gdtf`, `export-gdtf`, `import-mvr`, `export-mvr`, `apply-ies`, `import-splat` | Interchange |
| `artnet-test <show.g3d> [--sacn]` | Send a test pattern to the app |
| `bench [--fixtures 100,500,1000] [--show <file>]` | Performance benchmark |
| `rest <show.g3d> [--together]` | Stand objects on the ground below them |
| `logo <logo.png\|.svg>` / `logo --remove` | Logo printed on every report |

Run `gnom3d-cli` with no arguments for the full usage.

## Building from source

Requirements: [Rust](https://rustup.rs) 1.90 or newer and a GPU with Vulkan, Metal or DirectX 12.
On Debian/Ubuntu also install:

```sh
sudo apt install build-essential pkg-config libasound2-dev libssl-dev libxkbcommon-dev libwayland-dev \
  libx11-dev libxi-dev libxcursor-dev libxrandr-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev
```

```sh
git clone https://github.com/sanlega/gnom3d.git && cd gnom3d
cargo run --release -p gnom3d                                   # desktop app
cargo run --release -p gnom3d -- shows/festival.g3d             # open a show
cargo run --release -p gnom3d-cli -- render shows/festival.g3d view.png --mode path_traced --spp 256
cargo run --release -p gnom3d-mcp -- --root .                    # MCP server over stdio
```

Before sending changes run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`
and `cargo test --workspace` (GPU tests print `SKIPPED` without an adapter). See [AGENTS.md](AGENTS.md) and
[STYLE.md](STYLE.md) for conventions.

## Language

The interface, reports and command line are available in **English** and **Spanish**. GNOM3D follows the system
language (English for any other) and you can change it in **View › Language**; the choice is remembered. Set
`GNOM3D_LANG=en` or `GNOM3D_LANG=es` to force one. All user-facing text goes through the `gnom3d-i18n` crate, and a
test makes sure every text has its translation.

## Safety

GNOM3D starts as an isolated simulation: **nothing in it transmits DMX to real equipment**. Art-Net and sACN are only
received. The CLI's test sender targets loopback by default. The MCP server restricts paths to a root folder, asks for
confirmation before deleting, and over HTTP only listens on loopback unless a token is configured.

## Documentation

| | English | Español |
|---|---|---|
| User manual | [docs/MANUAL.md](docs/MANUAL.md) | [docs/MANUAL.es.md](docs/MANUAL.es.md) |
| Feature matrix (what is verified) | [FEATURES.md](FEATURES.md) | [FEATURES.es.md](FEATURES.es.md) |
| MCP server | [MCP.md](MCP.md) | [MCP.es.md](MCP.es.md) |
| Architecture | [ARCHITECTURE.md](ARCHITECTURE.md) | [ARCHITECTURE.es.md](ARCHITECTURE.es.md) |
| Performance | [PERFORMANCE.md](PERFORMANCE.md) | [PERFORMANCE.es.md](PERFORMANCE.es.md) |
| Roadmap | [ROADMAP.md](ROADMAP.md) | [ROADMAP.es.md](ROADMAP.es.md) |
| UI style guide | [STYLE.md](STYLE.md) | [STYLE.es.md](STYLE.es.md) |
| Changelog | [CHANGELOG.md](CHANGELOG.md) | [CHANGELOG.es.md](CHANGELOG.es.md) |
| Design decisions (ADRs) | [docs/adr](docs/adr) | [docs/adr](docs/adr) (`*.es.md`) |
| Third-party assets | [ASSETS_LICENSES.md](ASSETS_LICENSES.md) | [ASSETS_LICENSES.es.md](ASSETS_LICENSES.es.md) |

## Project layout

```
apps/desktop   gnom3d        egui desktop app (editor, live, patch, agents, render window, library)
apps/cli       gnom3d-cli    command line
crates/core                  scene, command bus with undo, fixtures, DMX, photometry, geometry, splats
crates/renderer              wgpu engine: raster, volumetrics, shadows, path tracer
crates/artnet                Art-Net / sACN input, merge, recording, timecode, discovery
crates/gdtf  crates/mvr      GDTF and MVR interchange
crates/reports               PDF dossier, plots, rider, CSV
crates/mcp_server            gnom3d-mcp: tools, resources, prompts, transactions
crates/i18n                  English / Spanish text
shaders/                     WGSL shaders
```

## License

GNOM3D is dual-licensed under the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at your
option. The bundled fixture library is converted from the [Open Fixture Library](https://github.com/OpenLightingProject/open-fixture-library)
(MIT); see [ASSETS_LICENSES.md](ASSETS_LICENSES.md) for every third-party asset.

<p align="center"><sub>Made by Santi Legaristi · part of the DMX-GNOME family</sub></p>
