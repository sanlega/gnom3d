[Español](MANUAL.es.md)

# GNOM3D User Manual

A practical guide for lighting designers and technicians. It covers the current features of the desktop app (`gnom3d`), the command-line tool (`gnom3d-cli`) and the MCP server (`gnom3d-mcp`).

## Contents

1. [What GNOM3D is](#1-what-gnom3d-is)
2. [Installation](#2-installation)
3. [Your first show](#3-your-first-show)
4. [Connecting your console](#4-connecting-your-console)
5. [Recording and playing back DMX sessions](#5-recording-and-playing-back-dmx-sessions)
6. [Optics](#6-optics)
7. [Real fixtures (GDTF)](#7-real-fixtures-gdtf)
8. [Exchange (MVR)](#8-exchange-mvr)
9. [Reports](#9-reports)
10. [AI agents (MCP)](#10-ai-agents-mcp)
11. [Keyboard shortcuts](#11-keyboard-shortcuts)
12. [File formats](#12-file-formats)
13. [Troubleshooting](#13-troubleshooting)
14. [Known limitations](#14-known-limitations)

---

## 1. What GNOM3D is

GNOM3D is a 3D visualizer and show design tool written in Rust. You can build the venue, hang fixtures, patch DMX and see in real time what an external console sends over Art-Net or sACN. Everything runs locally; connecting AI agents through MCP is optional.

GNOM3D **is not a console or a controller**. It has no cue lists and no show timeline: you program the show on your external console, and GNOM3D draws the result. The manual intensity, color, pan, tilt, zoom and optics controls in the inspector are there to check positions, test the rig and prepare views or reports.

### Simulation mode and safety

- The desktop app shows the **SIMULATION** badge in the top bar and starts with the message "Simulation mode: no DMX is sent to physical devices." in the status bar.
- **No part of `gnom3d` or `gnom3d-mcp` transmits DMX to the network.** The Art-Net and sACN receivers only listen.
- The only program that sends DMX packets is the test sender `gnom3d-cli artnet-test`, which targets `127.0.0.1` (local loopback) by default.
- The main viewport is always in **work mode**: fixed studio lighting, beams drawn as simple cones and lenses in their color, with no shadows, haze or bloom. You can see everything from any angle and it barely uses the GPU.
- **Realistic render** (toolbar button, **View** menu or the **R** key) opens a separate window with the full simulation (photometric light, shadows, haze and bloom). At the top you pick the mode (**Realistic**, **Photorealistic**, **Lux**, **Clay**, **Beams**, **Wireframe**), the quality, and **Save image…** (a PNG of what you see). The panel on the right is the camera:
  - **Photorealistic** (shown at the top of the panel in that mode): the scene is frozen when the render starts (a running show or a video do not restart the calculation) and is refined up to 64, 256 or 1024 samples, with a progress bar. **Denoise** cleans the picture from the very first samples without crossing edges or smearing lenses. "Capture the show now" takes the current state again and starts over; editing the document does too. Moving the camera does not throw away the work done: each pixel reuses its history from the previous frame, so the picture stays clean while you orbit and refines again when you stop. With a GPU that supports ray tracing (Vulkan) it uses hardware RT (the top bar says "Hardware RT" or "Software RT"); `GNOM3D_SOFTWARE_RT=1` forces the software path.
  - **Viewpoint**: "Same as viewport" (same framing and lens as the viewport), "Free camera" or one of the show's cameras. **Lens** in mm (full-frame equivalent; 29 mm ≈ the viewport) for the free camera. On the picture, dragging orbits, dragging with the wheel pressed or **Shift** + drag pans, and the wheel zooms; moving the picture switches to the free camera from that same position and lens. "Take viewport view" puts it where the viewport camera is.
  - **Exposure**: manual in stops (EV) or **Auto**, which meters like a camera (center-weighted, ignoring the black sky and the lenses, ±6 EV) and adapts in about 0.5 s; in Auto the slider is the compensation. **House light**: the venue's light without the show, in lux (0 = black, 3 = festival night, 50+ = lit arena).
  - **Color**: camera styles (**Natural**, **Cinema**, **Concert photo**, **Television**), **White balance** in kelvin (at 3200 K tungsten looks white and cold LEDs look blue), contrast (applied to the final picture: separates shadows and highlights while white stays white), saturation and the **Highlights** curve (**Neutral** = faithful LED color; **Filmic** = bright lights go to white without shifting hue; **Contrast** = ACES). Double-click a slider to reset it to its default.
  - **Lens effects**: glow (bloom) and vignette.
  - **Performance**: internal resolution (50/75/100 %), fps limit (15/30/60) and the window's own **Work light** (a white overhead light that is not DMX and does not glow in the haze; off by default). When the scene and the camera are still, the window stops drawing; when minimized, it does not draw.

### Conventions

- **Units:** project files use meters and degrees. In **View › Units** you can display and edit distances in `m`, `cm`, `mm`, `ft` or `in`.
- **Axes:** `+X` to the right of the stage as seen from the audience, `+Y` up, `+Z` towards the audience.
- **DMX universes:** numbered from `1` (`1..63999`, the sACN convention). In Art-Net, universe `0` is GNOM3D universe `1` (`Art-Net universe + 1 = GNOM3D universe`).

### Language

- The interface follows the system language: Spanish if the system is in Spanish, English for any other language.
- To change it, use **View › Language** (in the Spanish interface it reads **Ver › Idioma (Language)**). The choices are **System**, **English** and **Español**. The change applies immediately.
- The choice is saved next to the report logo (`%APPDATA%\GNOM3D\language`; on Linux/macOS `~/.config/GNOM3D/language`) and kept for the next starts.
- The environment variable `GNOM3D_LANG=en` or `GNOM3D_LANG=es` forces the language over all of the above.
- `gnom3d-cli` and `gnom3d-mcp` follow the same language, and reports (PDF and CSV) come out in the active language. The English CSV uses `,` as the separator; the Spanish one uses `;` (what Excel expects with a Spanish locale).

---

## 2. Installation

### Prebuilt binaries

Tagged versions (`v*`) are published on [GitHub Releases](https://github.com/sanlega/gnom3d/releases):

- **Windows (`x86_64`):** installer `GNOM3D-<version>-windows-x64-setup.exe`, or the archive `gnom3d-<tag>-windows-x86_64.zip`
- **macOS (Apple Silicon):** disk image `GNOM3D-<version>-macos-arm64.dmg`, or the archive `gnom3d-<tag>-macos-aarch64.tar.gz`
- **Linux (`x86_64`):** `gnom3d-<tag>-linux-x86_64.tar.gz`

**Windows installer.** Run it and follow the wizard (English or Spanish). It installs for the
current user, or for everyone if you choose so, adds GNOM3D to the Start menu and, if you tick
them, a desktop shortcut and the `.g3d` file association, so double-clicking a show opens it. It
can be removed from *Settings › Apps*. The installer is not code-signed yet: if SmartScreen shows
"Windows protected your PC", choose *More info › Run anyway*.

**macOS disk image.** Open the `.dmg` and drag GNOM3D onto Applications. The app is not notarized
yet, so the first time macOS refuses to open it: go to *System Settings › Privacy & Security* and
press *Open Anyway* next to the GNOM3D message. macOS then asks once for permission to use the
local network (Art-Net and sACN input) and, if you use LTC timecode, the microphone. When started
from the Dock or Finder, the MCP server's root folder is `Documents/GNOM3D`.

Each archive contains the three executables (`gnom3d`, `gnom3d-cli` and `gnom3d-mcp`), `README.md`, `ASSETS_LICENSES.md` and the license files (`LICENSE*`).

Each release includes `SHA256SUMS.txt` so you can check the download:

```sh
# Linux
sha256sum -c SHA256SUMS.txt --ignore-missing

# macOS
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

```powershell
# Windows (PowerShell)
Get-FileHash .\gnom3d-<tag>-windows-x86_64.zip -Algorithm SHA256
```

Unpack the archive into any folder and run `gnom3d` (or `gnom3d.exe` on Windows).

### Building from source

You need a Rust toolchain `1.90` or newer and a GPU supported by `wgpu` (on Linux, besides the X11/Wayland headers, install `libasound2-dev` and `pkg-config` for MIDI/LTC timecode support).

```sh
cargo build --release --workspace
```

The executables end up in `target/release/`. You can also run them directly with Cargo:

```sh
cargo run --release -p gnom3d                           # opens the app with the concert template
cargo run --release -p gnom3d -- show.g3d               # opens a specific project
cargo run --release -p gnom3d-cli -- info show.g3d      # command-line tool
cargo run --release -p gnom3d-mcp -- --root .           # MCP server over stdio
```

---

## 3. Your first show

Opening `gnom3d` without arguments loads a concert template with 24 moving heads. The top bar splits the work into four workspaces:

- **Design** (`1`): build the venue, structures and fixtures; the inspector for the selected object appears on the right (or the atmosphere when nothing is selected).
- **Live** (`2`): Art-Net/sACN input, merging, universe status, recording and atmosphere. When you enter **Live**, the **Work light** turns off automatically; it turns back on when you go to another workspace.
- **Patch** (`3`): DMX address table, auto-patch and the channel monitor at the bottom.
- **Agents** (`4`): built-in MCP server and activity log.

### Templates

From **File** you can start from scratch or from a scene that is already built and patched from `1.001`:

- **New empty project**: a scene with no objects.
- **New from concert template**: 12 × 8 × 1.2 m stage, truss rows at 7.5 m with 24 moving heads, 6 LED PAR backlights and 2 front PAR 64s.
- **New from theatre template**: 10 × 7 × 1 m stage, side stairs, audience seating, walls, FOH bar and wash truss (6 PAR 64s and 6 washes), cyclorama, black legs and border, a red house curtain drawn open and a lectern.
- **New from club template**: 6 × 4 × 0.6 m stage with a DJ booth in a 16 × 12 × 5 m room, ground support goalpost with 4 beams and 4 washes, 4 LED bars along the stage edge, string curtain, PA with subwoofers, DJ monitor, columns and a bar.
- **New from arena template**: 16 × 10 × 1.5 m stage in a 40 × 30 × 12 m hall, front and rear ground support (towers with sleeve blocks and hoists), side towers with washes, flown FOH truss with hoists (36 fixtures), black backdrop, drum riser, flown line arrays, subwoofers, monitors, crowd barrier and an FOH tent with a table.
- **New from outdoor template**: 18 × 12 × 1.8 m stage, three 12 m ground support goalposts, side towers, 8 uplights (54 fixtures), lighter haze (`0.012 /m`), PA towers with line arrays, subwoofers, barrier, loading ramp, drum riser and an FOH tent.

From the CLI you can write any of these templates to a `.g3d` file:

```sh
gnom3d-cli new show.g3d --template theatre --name "Theatre tour"
gnom3d-cli new show.g3d --template concert --fixtures 48
```

Valid values for `--template` are `empty`, `concert`, `theatre`, `club`, `arena` and `outdoor`.

### The Library window

Press `L`, the **Add from the library** button in the left panel, or **View › Library**.

- At the top there is the **Search fixtures, structures, models…** field, the **All**, **Moving heads**, **PARs and bars**, **Structures** and **Models** filters, and the **Import GDTF…** and **Import GLB…** buttons, plus **Import capture…** for real venues.
- The cards with 3D thumbnails are on the left. When you pick a card, the right column shows a rotating 3D preview (drag to rotate, wheel to zoom, double-click to reset) and its spec sheet (**Manufacturer**, **Type**, **Power**, **Flux**, **Beam**, **Pan / tilt**, **Speed**, **Color**, **Weight**, **DMX modes** and **Data**).
- The built-in library includes nine generic types whose values are marked **Estimated** (they do not match any real manufacturer's model):
  - `LED Moving Spot (400 W class)`
  - `Discharge Moving Beam (300 W class)`
  - `LED Moving Wash (19x15 W class)`
  - `PAR 64 (1000 W tungsten, CP62)`
  - `LED PAR RGBW (7x10 W class)`
  - `LED Batten RGB 1 m (12 cells)` (1-cell mode or 12 individual RGB cells)
  - `LED Pixel Bar RGBW 1 m (8 cells)` (8 individually addressable RGBW cells)
  - `CMY Moving Spot (600 W class)` (subtractive CMY + CTO mixing)
  - `Discharge Moving Spot, Colour Wheel (250 W class)` (8-slot color wheel)

It also ships with **real fixtures**: 479 types from 98 brands taken from the Open Fixture Library, with their DMX modes, color wheels, gobos, prisms and pixels. Use the **All brands** drop-down to show only one brand. If a fixture is missing some data (flux, beam angle, speeds), it is estimated and its spec sheet says so. Lasers, smoke machines and pyrotechnics are not included. Brands that are missing (for example V-Show) can be added with **Import GDTF…**.

Each fixture is drawn with its family's model (spot, beam, LED wash, moving bar, LED PAR, PAR64, LED bar, panel, blinder, strobe or profile) stretched to its dimensions. Its LEDs are drawn on the front face in rings, a grid or a line depending on the fixture, and each cell takes the color of its pixel when DMX arrives. The **Amber**, **Lime** and **UV** channels tint the beam approximately.

Structures (stage, truss, blocks, stairs, LED screen, audience, haze…) are added from the **Library** (**Structures** filter). To create a fixed camera from the current framing, use **View › Save camera from this view**; to import a model, **File › Import GLB model…**.

There are also generic rigging, scenery and sound pieces (representative dimensions, no brand or weight; they are visual only and do not calculate loads). All of them are edited in the inspector:

- **Triangle truss**, **Ladder truss**, **Bar / pipe** and **Circular truss**: truss has a **Profile** and a **Curve radius**. With radius 0 it is straight; with a radius it curves around its origin (the center of the circle), and with a length of 2π·radius it closes the circle. The minimum radius is 0.5 m.
- **Ground support tower** (height, and the height of the **Sleeve block**; 0 = no sleeve block), **Chain hoist** (the origin is the hook; the chain goes up) and **Tripod** with a T-bar.
- **Platform** and **Drum riser**: 2 × 1 m decks at any height, with **Skirt** and **Casters**. **Ramp** (rises towards its local -Z, like stairs), **Railing**, **Crowd barrier** (1 m sections; the audience is on its +Z side), **Lectern**, **Table** and **FOH tent**.
- **Black drape**, **Cyclorama**, **String curtain** and **Scrim**: a drape hangs up from its origin, facing +Z, with editable type and color. The scrim is drawn as an open mesh (the visualizer has no transparency).
- **Line array** (number of boxes and splay per box; the origin is the bumper), **Subwoofer**, **Floor monitor** and **Speaker**.
- Venue **Column**.

In the reports they appear under the **Rigging**, **Scenery** and **Sound** families (railings and barriers summed in meters), in the top and front plots, and in MVR as a `<SceneObject>` with its box.

### Adding and hanging fixtures

- **On the floor / at the orbit point:** double-click a card or press **Add to the scene**.
- **Hanging on a truss:** select a truss in the scene (before or while the library is open). The library's main button changes to **Hang on \<truss name\>**. Pressing it adds the fixture as a child of that truss, upside down (`180°` on X), 18 cm below it, in the first free 60 cm slot (a slot counts as taken if another fixture is less than 30 cm away). If the truss is full, the fixture goes on the floor and a warning appears in the status bar. To place on the floor without deselecting the truss, press **On the ground instead**.
- **Hierarchies (Hang from):** you can hang or release any object with the **Hang from** selector in the inspector's **Object** section (it keeps its world position and converts its coordinates to local ones relative to the parent). In the **Scene** list, children are indented under their parent and can be collapsed. When you move or rotate a truss with the mouse or the gizmo, every fixture hanging from it moves along; if you delete a parent, its children stay free at their world position, and `Ctrl+Z` restores the link. The templates already hang their fixtures on the right trusses and towers.
- **Joining trusses:** when you drag a truss with the mouse near the end of another (closer than 40 cm), the ends snap together. For corners, T-joints and crosses, add a **Truss corner** (a ~290 mm joint block) from the library: a truss end dragged near any of its six faces snaps to it, and a dragged corner snaps to truss ends.
- **Arranging several objects:** select several objects (`Ctrl+click` or by dragging a rectangle on empty space) and open the inspector's **Arrange** section to **Align** (relative to the last clicked object, needs 2+), **Distribute** at equal distances (needs 3+) or **Create array**, linear or **Circular**.
- **Editing fixtures as a group:** if you select several fixtures and change a control in **Light** or **Optics**, only the parameter you touch is applied to all selected fixtures; their other values are kept.

### A real venue (gaussian splat)

A 3D capture of the site (Scaniverse, Polycam, Luma, Postshot…) exported as `.ply`, `.splat` or `.spz` can be used as the venue.

1. **File › Import venue capture…**. It takes a few seconds: GNOM3D levels it (by its walls if there are any, so a real slope stays a slope) and builds the mesh that casts shadows and cuts the beams. The view moves into the room.
2. **Set the scale:** in the inspector, press **Mark two points**, click two points whose distance you know (the further apart, the more accurate), type the **Real distance** and press **Fit scale**.
3. If the room ended up lying on its side, use **Turn on X** or **Turn on Z**: it turns 90° and levels again.
4. To move or turn it on the floor, untick **Locked**. Tick it again so you don't drag it by accident.
5. **Venue light:** 0 leaves only the show's light. Raise it to see the room with its lights on.
6. **Crops:** delete clutter, people or noise inside a box, or keep only what is inside. If the room has a ceiling, deleting it lets you see it in the **Top** view; keep in mind it then no longer casts shadows either.

**Show instead of the capture** displays the approximate mesh. The lux and clay modes and ray tracing use it too. From the CLI: `gnom3d-cli import-splat show.g3d room.ply --scale 1.0`.

Limits: the capture keeps the shadows and highlights of the day it was taken, has no view-dependent reflections, and the mesh rounds off details of a few centimeters.

### Resting on the ground

Select objects and press `G` (or right-click › **Rest on the ground**). It works on captures, stages, platforms, ramps and stairs.

- **Platforms, towers, tables and tents** stay level at the highest point they stand on, and each leg goes down to its own floor. The inspector shows **Legs from X to Y m**.
- **Subwoofers, wedges, smoke machines, barriers and railings** tilt with the slope (up to 25°).
- **Audience:** each person stands on their own floor.
- **Rest together, at the same height:** for a whole rig. Everything moves up by the same amount, trusses and fixtures included, and only the legs change.

A resting object (**Ground** › **Resting** in the inspector) rests again by itself when you move it. If you raise or lower it by hand, it becomes free. From the CLI: `gnom3d-cli rest show.g3d --only Platform --together`.

If the capture has a hole, the surrounding floor is used. If it has noise underneath and something sinks, remove that noise with an entry in **Crops**.

### Layers

Each object can have a **layer** (for example "Lighting", "Rigging" or "Audience"). Type it in the inspector's **Layer** field or pick an existing one with the **▾** button (**No layer** removes it). In the explorer, the **Layers** section lists each layer with its number of objects: click the name to select them all, and use **Hide**/**Show** and **Lock**/**Unlock** for the whole layer at once (undo with `Ctrl+Z`). The explorer's search also finds objects by layer. When you import an MVR, each object keeps its `<Layer>`, and agents can change it with `scene_update_object` (the `layer` field).

### DMX patch

You can patch fixture by fixture or in bulk:

1. **One at a time:** select a fixture and open the inspector's **DMX** section. Pick the DMX **Mode**, tick the box next to **Address** and set the universe (`U 1..63999`) and the channel (`@ 1..512`).
2. **In bulk:** switch to the **Patch** workspace (`3`). Pick the **First universe** and press **Patch the missing ones** (assigns consecutive addresses without splitting a fixture across universes) or **Repatch all** (recalculates the whole patch from that universe).

If two fixtures overlap or one goes past channel 512, a yellow warning appears above the table (`FIXTURE`, `TYPE`, `ADDRESS`, `CHANNELS`). On the right is the **DMX MONITOR** with the 512 channels (`000`–`255`) of the chosen universe: it shows "what arrives over the network" when DMX is being received, or "computed from the fixtures' state" if no signal has arrived. Clicking a fixture in the table makes the monitor jump to its universe and highlights its channels in orange.

### Saving and autosave

Save with **File › Save** (`Ctrl+S`) or **Save as…**. Every 60 seconds, if there are unsaved changes, GNOM3D writes an automatic copy to the system's temporary folder (`gnom3d-autosave.g3d`). If the app closed unexpectedly, the **Recover the unsaved work?** window appears the next time you open it, with **Recover** and **Discard**.

---

## 4. Connecting your console

GNOM3D listens for network DMX traffic from the moment it starts.

### Ports and protocols

| Protocol | UDP port | Listen address | Universe numbering | Notes |
| --- | --- | --- | --- | --- |
| Art-Net 4 (`ArtDmx`) | `6454` | `0.0.0.0:6454` | `0..32767` → `1..32768` in GNOM3D (`n + 1`) | Unicast or broadcast. Fixed priority `100` when arbitrating against sACN. |
| sACN (ANSI E1.31) | `5568` | `0.0.0.0:5568` | `1..63999` → same in GNOM3D (`n`) | Unicast to this computer or multicast (`239.255.hi.lo`, automatic subscription to the patched universes on the default interface). |

In sACN, GNOM3D only processes dimmer data packets (start code `0x00`), ignores packets with the *preview* flag set, and drops a source immediately when it sends `Stream_Terminated`.

### The Live panel

Press `2` or the **Live** tab. The right panel groups the input and monitoring controls:

- **Inputs:** switches to start or stop listening for **Art-Net** (`UDP 6454`) and **sACN** (`UDP 5568`). If a port cannot be opened, the error message is shown here and a red badge appears in the status bar.
- **Timecode:** source selector (**Art-Net**, **MIDI**, **LTC** or **None**), MIDI port or audio input selector when relevant, the current value, and warnings if there is no device or permission. By default it listens to **Art-Net** only; MIDI or audio devices are only opened when you choose them.
- **Recording:** controls to record and play back DMX sessions (see [section 5](#5-recording-and-playing-back-dmx-sessions)).
- **Merge:** **HTP** / **LTP** selector and last-look control.
  - When several sources reach the same universe, only the active sources with the **highest priority** count (Art-Net counts as `100`; sACN goes from `0` to `200`).
  - When several active sources share the highest priority, their values are combined channel by channel according to the chosen mode: **HTP** (default, highest value wins) or **LTP** (the source that last changed that channel wins).
  - Up to **8 sources per universe** are accepted; any more are ignored. A source that stops sending for **2.5 s** leaves the merge.
  - **Last look hold:** when all sources stop sending, GNOM3D keeps the last received state on screen (just like a DMX-GNOME node) and shows "No signal · holding the last look" in the status bar and "No signal: the last look is held." in the **Merge** section.
  - **Release the last look:** clears all received universes from memory and returns the viewport to the state saved in the project.
- **Universes:** a table with the columns `UNIV.`, `SOURCE`, `PRIO.` and `STATE` for each patched universe or universe with incoming traffic.
  - `SOURCE` shows the protocol and the source name (sACN) or IP (Art-Net), or "N sources · HTP/LTP" when several are being merged. Hovering lists every source with its IP:port, priority and packets received.
  - `STATE` shows **live**, **stopped · holding** or **no data**. If a universe receives data but no fixture is patched to it, the note "no fixtures" appears.
- **Atmosphere:** **Haze** (density in `/m`) and **Front brightness** (Henyey-Greenstein anisotropy `g`) controls.
- **Local haze:** the **Local haze** button in the left panel creates a haze box (8 × 5 × 8 m, `0.08 /m`) that adds to the general haze; with the general haze at 0 you can have haze in just one area. In the inspector you set **Width**, **Height**, **Depth** and **Density**. The density fades out over the outer 30 % of the box. The viewport shows its outline (in the accent color when selected) and it only lights up where beams cross it. At most **8** are drawn at once.
- **Haze machine:** the **Haze machine** button places a hazer on the floor that blows towards its local `+Z`. Its **Output** (0–100 %) is set in the inspector or, if you give it a DMX address (one channel, `0–255`), comes from the console. While it runs, a haze plume grows in front of it and the whole room gradually fills up (at full output, around 60 % in a minute); when it stops, the haze clears in a few minutes. The rates are **estimated**, not measured. The plume counts towards the 8 haze volumes. In still renders (CLI and MCP) the machine is shown already settled at its output. GNOM3D only listens to that channel: it never drives a real machine.
- **Low fog machine:** the **Low fog machine** button (or the **Low fog** checkbox in a machine's inspector) spreads a dense layer about 40–60 cm high towards its local `+Z`, without filling the room. The layer stays at the machine's height: put it on the floor or on the platform where you want the fog (it does not spill over the stage edge). It has the same DMX channel and the same estimated rates as the haze.
- **Wind:** **Atmosphere › Wind** sets an air current along X and Z (m/s, up to 20). It pushes haze plumes and low fog layers in that direction, as if the air carried them while they come out at about 3 m/s (estimated). It does not affect the room's general haze. Over MCP: `atmosphere_set` with `wind: [x, y, z]`.

The green **ART-NET IN** and **SACN IN** badges appear in the bottom status bar while active traffic is coming in.

### Timecode

GNOM3D receives SMPTE timecode (read only, it never sends it) from three sources, selectable in **Live › Timecode**:

- **Art-Net** (default): reads **ArtTimeCode** (Art-Net 4) packets on UDP port `6454`.
- **MIDI (MTC):** receives *quarter-frame* messages (`0xF1`, reassembled with the standard 2-frame offset) and *full-frame* SysEx (`F0 7F … 01 01 hh mm ss ff F7`) from the MIDI input port you choose.
- **LTC (audio):** decodes SMPTE LTC (*biphase-mark*, 80-bit frame with sync word `0x3FFD` and *drop-frame* flag) from any channel (up to 8) of the selected audio input.
- **None:** turns timecode reception off.

For safety and performance, GNOM3D does not open any MIDI port or audio input at startup: it only opens them when you select a specific device in **Live › Timecode**. While frames are arriving (with a 2 s grace period after the last one), the status bar shows `TC <source> HH:MM:SS:FF` (`Art-Net`, `MIDI` or `LTC`), and hovering shows the detected rate (`24 fps`, `25 fps`, `29.97 DF` or `30 fps`). It is for information only: it does not fire cues and is not stored in `.g3drec` recordings.

### Testing without a console (`gnom3d-cli artnet-test`)

To check the patch and the visualization without connecting a physical desk, open the project in `gnom3d` and run this from another terminal:

```sh
# Sends Art-Net (and ArtTimeCode at 25 fps) to 127.0.0.1:6454 for 30 s
gnom3d-cli artnet-test show.g3d

# Sends sACN (priority 100, source "gnom3d-cli") to 127.0.0.1:5568
gnom3d-cli artnet-test show.g3d --sacn

# Change the target or the duration
gnom3d-cli artnet-test show.g3d --target 127.0.0.1:6454 --seconds 120
```

It animates pan, tilt and color with the dimmer at 100 % and the shutter open on every patched fixture in the file (including individual cells on multi-pixel bars and animated patterns on patched LED screens), at about 40 Hz. Press `Ctrl+C` to stop it.

### With a DMX-GNOME node

GNOM3D finds nodes and reads their status, but never changes their configuration: that is done from the node's own web interface.

- **Seeing the nodes:** in **Live › Nodes**, press **Find nodes**. The Art-Net nodes that reply are listed (name and IP); DMX-GNOME nodes carry the `DMX-GNOME` tag. A DMX-GNOME node replies at most every 2 s; if it stops replying for more than 30 s, its name is dimmed.
- **Finding DMX-GNOME over mDNS:** press **Find DMX-GNOME over mDNS** to find the nodes that announce the `_dmxgnome._tcp` service on the local network (3 s). It works even if the node does not answer ArtPoll (for example, if Art-Net cannot listen on this computer). It shows the name, IP and firmware version, with the same **Read status** and **Open its web page** buttons. It only sends mDNS queries; on Windows, the firewall may ask for permission the first time.
- **Read status:** shows the port mode (DMX output, DMX input or pixels), the universe, the merge, the number of sources and, in DMX input, where it sends Art-Net to (`port.inTarget`).
- **Open its web page:** opens `http://<node IP>/` in the browser so you can configure it.

1. **Connecting to the node's web page:**
   - In **hotspot** mode (factory settings: WiFi network `DMXgnome-XXXX`, password `dmxgnome`), the web interface is always at `http://2.0.0.1` (subnet `2.0.0.0/8`; your computer will get a `2.x.x.x` IP).
   - If the node has already joined the venue's WiFi (**join** mode), reach it by its IP on that network or over mDNS (`http://<name>.local`, service `_dmxgnome._tcp`). If it cannot join the WiFi within `wifi.joinTimeout` s, it opens its own hotspot again (LED 2 orange).
2. **Bringing a wired DMX console into GNOM3D:**
   - In the node's web page, set the port to **DMX input** mode (`port.mode = dmx_in`). This change restarts the node for about 4 s (LED 3 stays cyan while wired DMX is coming in and white when there is no signal).
   - Set the input target (`port.inTarget`) to **your computer's IP** (recommended over WiFi, to send unicast) or to `auto` (broadcast on the current network).
   - Set the Art-Net universe (`port.universe`, `0`–`32767`). Remember the Art-Net offset: `port.universe = 0` arrives in GNOM3D as universe `1`.
3. **Merging the wired console with another network source (optional):**
   - The node has a single DMX transceiver, so it cannot read and output DMX on the same cable at the same time. If you want to merge the wired desk with another network source before sending it to GNOM3D, set `port.mergeIn = true` in `dmx_in` mode, choose `port.merge` (`htp` or `ltp`) and set the network universe to merge (`port.mergeUniverse` for Art-Net — same net/subnet as `universe` and different from it — or `port.sacnUniverse` for sACN). The node sends the merged result over Art-Net on `port.universe` to `port.inTarget` (up to 50 fps).
4. **Using the node as an output (`dmx_out`) alongside GNOM3D:**
   - If your console already outputs Art-Net or sACN over the network, you can keep the node in `dmx_out` driving the real fixtures and send the same universe to GNOM3D in parallel (by broadcast/multicast or by adding a second unicast output to the computer's IP).

---

## 5. Recording and playing back DMX sessions

In **Live** (`2`), the **Recording** section captures what comes from the console so you can review it later without it.

### Recording

1. With the console sending to GNOM3D, press **Record**.
2. The red **REC m:ss.d** badge appears in the status bar and the panel shows "Recording m:ss.d · N changes". Only the changes of each already-merged universe are stored, so static passages take almost no space (512 MiB limit).
3. Press **Stop and save…** and choose a `.g3drec` file name (`session.g3drec` by default). If you cancel the dialog, the recording is discarded.

### Playing back

1. Press **Open recording…** and select a `.g3drec` file.
2. Playback starts automatically and the amber **RECORDING** badge appears in the status bar.
3. Use **Pause** / **Play** and the time bar to move through the session. Pressing **Play** at the end starts again from the beginning.
4. Press **Close the recording** to return to normal mode.

**Important:** while a recording is open, the scene follows the recording, not the network. Once you close it, GNOM3D shows what arrives over Art-Net/sACN again.

### Show audio

In **Live › Show audio**, press **Load WAV track…** (16, 24 or 32-bit PCM or 32-bit float, mono or stereo, 8 to 192 kHz; up to about 80 min at 48 kHz). It plays through the system's default audio output.

- **Follows the recording:** plays while the open DMX recording plays, from the same point. The audio keeps the time and the recording follows it, so they don't drift even if the window runs slowly. Moving the recording's time bar moves the audio too.
- **Follows the timecode:** plays while timecode arrives from the source chosen in **Timecode** (Art-Net, MIDI or LTC) and stops if it stops arriving for half a second. **Starts at** is the timecode second where the track starts (01:00:00:00 is 3600 s); **Here** takes the timecode currently arriving. If the console jumps, the audio jumps with it (from a 150 ms difference).
- **Testing without a console:** load a track, choose **Follows the timecode** with **Starts at** = 0 and run `gnom3d-cli artnet-test show.g3d`, which sends timecode from 00:00:00:00.

---

## 6. Optics

GNOM3D simulates optical effects both on lit surfaces and inside the volumetric beams in the haze. In the inspector of a fixture that supports them:

- **Shutter** and **Strobe** (**Light** section): **Open** checkbox and **Strobe** slider from `0` to `20 Hz` (`0` = steady light; pulses with a 25 % duty cycle).
- **Iris (closing)** (**Optics** section): from `0 %` (open) to `100 %` (fully closed, narrowing the beam angle down to 15 % of the open angle). It narrows the beam without raising the intensity at the center.
- **Frost**: from `0 %` to `100 %`. Widens the beam up to ×1.6 while keeping the total lumens (the center intensity drops as the light spreads) and softens the edges of the beam and the gobo.
- **Gobo** and **Gobo rotation**: five procedural gobos plus open (**Open**, **Dots**, **Star**, **Breakup**, **Ring**, **Bars**); on fixtures imported from GDTF with gobo images, the list shows **Gobo n (image)**. Rotation from `-60` to `+60 rpm` (`0` = still, negative = counter-clockwise).
- **Prism** and **Prism rotation**: **3 facets** checkbox and rotation from `0` to `30 rpm`.

The analytic illuminance calculation (`lx`) takes intensity, zoom, frost and iris into account; it ignores strobe, gobos and prism.

### "Extended" DMX modes of the generic types

The generic types start in `Standard` mode, which has no optics channels. To control iris, frost, gobo or prism from the external console, pick an `Extended` mode in the inspector's **DMX** › **Mode**:

| Generic type | Standard mode | Extended mode |
| --- | --- | --- |
| `LED Moving Spot (400 W class)` | `Standard 11ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, R, G, B, W, Zoom) | `Extended 16ch` (+ Iris, Frost, Gobo, GoboRotation, Prism) |
| `Discharge Moving Beam (300 W class)` | `Standard 9ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, R, G, B) | `Extended 12ch` (+ Gobo, GoboRotation, Prism) |
| `LED Moving Wash (19x15 W class)` | `Standard 11ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, R, G, B, W, Zoom) | `Extended 12ch` (+ Frost) |
| `PAR 64 (1000 W tungsten, CP62)` | `Dimmer 1ch` (Dimmer) | — |
| `LED PAR RGBW (7x10 W class)` | `Standard 6ch` (Dimmer, R, G, B, W, Shutter) | — |
| `LED Batten RGB 1 m (12 cells)` | `Standard 4ch` (Dimmer, R, G, B) | `Pixel 12xRGB 36ch` · `Pixel 12xRGB+Dim 37ch` |
| `LED Pixel Bar RGBW 1 m (8 cells)` | `Pixel 8xRGBW 32ch` (8 cells R, G, B, W) | `Pixel 8xRGBW+Dim 33ch` · `Single-cell 5ch` |
| `CMY Moving Spot (600 W class)` | `Standard 11ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, C, M, Y, CTO, Zoom) | `Extended 16ch` (+ Iris, Frost, Gobo, GoboRotation, Prism) |
| `Discharge Moving Spot, Colour Wheel (250 W class)` | `Standard 8ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, ColorWheel, Zoom) | `Extended 13ch` (+ Iris, Frost, Gobo, GoboRotation, Prism) |

### DMX channel convention of the generic types

This convention is GNOM3D's own, for its generic types (`crates/core/src/dmx.rs`):

| Channel | DMX values (0–255) | Behavior |
| --- | --- | --- |
| Shutter / strobe (`Shutter`) | `0–31` | Closed |
| | `32–63` | Open (steady light) |
| | `64–223` | Strobe from slow to fast (`1` to `20 Hz`) |
| | `224–255` | Open (steady light) |
| Iris (`Iris`) | `0` → `255` | `0` open → `255` fully closed |
| Frost (`Frost`) | `0` → `255` | `0` no frost → `255` full frost |
| Gobo (`Gobo`) | `0–9` | Open |
| | `10–19`, `20–29`, `30–39`, `40–49`, `50–255` | Bands of 10: gobo 1 (Dots), 2 (Star), 3 (Breakup), 4 (Ring), 5 (Bars) |
| Gobo rotation (`GoboRotation`) | `125–131` (`128 ± 3`) | Stopped (`0 rpm`) |
| | `0–124` | Counter-clockwise (up to `-60 rpm` at `0`) |
| | `132–255` | Clockwise (up to `+60 rpm` at `255`) |
| Prism (`Prism`) | `0–63` | Out |
| | `64–127` | In, still |
| | `128–255` | In and rotating (`0` to `30 rpm`) |
| CMY (`Cyan`, `Magenta`, `Yellow`) | `0` → `255` | Subtractive mixing: `0` white (open) → `255` removes its complementary component (`1 − v`) |
| CTO (`Cto`) | `0` → `255` | `0` lamp white → `255` warm tint (~3200 K) |
| Generic color wheel (`ColorWheel`) | Bands of 32 (`0–31` … `224–255`) | White, Red, Green, Blue, Amber, Cyan, Magenta, Yellow (discrete slot, no split colors or rotation) |
| Pixel cells (`CellRed`/`Green`/`Blue`/`White`) | `0` → `255` per cell | Each cell drives its own emissive segment and its own beam. In modes without a `Dimmer` channel, the cell's own RGB(W) channels set the brightness. |

### DMX LED screens

The **LED screen** object (`led_screen`) represents a video wall fed by DMX:

- **Geometry and resolution:** width and height in meters, and a pixel grid limited to between `1×1` and `64×36` pixels (set in the inspector or over MCP with `venue_create_led_screen` / `scene_update_object`). The emissive face looks towards local `+Z` (towards the audience), on a 10 cm dark housing.
- **DMX layout:** 3 consecutive channels (`R`, `G`, `B`) per pixel in row order (top to bottom, left to right), starting at the given universe and channel (`@ 1..510`). **No pixel is split across universes:** the first universe carries `(513 - address) / 3` pixels and each following universe carries up to `512 / 3 = 170` pixels starting at channel `1` (channels `511–512` stay free).
- **Performance:** the sRGB RGBA8 texture is uploaded to the GPU only on frames where some pixel changes.
- **Content (image or clip):** in the inspector's **Content** section, press **Image or clip (PNG)…** and pick one or more PNGs. One file is a still image; several are the frames of a clip in alphabetical order, looped at the given **Speed** (fps, 25 by default). They are scaled to the screen's pixel grid and stored inside the `.g3d` (at most 24 MiB of frames, about 2 min at 25 fps at 64×36). The content shows **until DMX reaches** the screen: from then on DMX takes over, and when the network goes quiet its last look stays. With **Speed** 0 it stays on the first frame. **Remove** deletes it. To extract the frames of a video: `ffmpeg -i clip.mp4 -vf fps=25 f%05d.png`. Over MCP: `venue_set_screen_media`. Still renders (CLI and MCP) show the first frame.

### Audience

The **Audience** object (`audience`) fills a rectangle centered on its position with standing people facing `-Z` (towards the stage if you place it in front). In the inspector you set **Width**, **Depth** and **Spacing** (0.4–5 m between people). There is room for at most **2000 people**: if a change goes over that, the value reverts and a warning appears. It is visual only: it does not appear in the rider, the plot or the MVR.

---

## 7. Real fixtures (GDTF)

GNOM3D reads **GDTF 1.1 and 1.2** files (`.gdtf`) so you can work with the addresses and modes of real fixtures.

### How to import

- **Desktop:** open the **Library** (`L`) and press **Import GDTF…**. The imported type appears filtered in the library, ready to add or hang.
- **CLI:**
  ```sh
  gnom3d-cli import-gdtf show.g3d fixture.gdtf
  ```
- **MCP:** the `fixture_type_import_gdtf` tool.

**Exporting a type to GDTF** (for another visualizer or console):

```bash
gnom3d-cli export-gdtf generic.spot fixture.gdtf
gnom3d-cli export-gdtf gdtf.manufacturer.model fixture.gdtf --project show.g3d   # type imported into a show
```

Over MCP: `fixture_type_export_gdtf`. It writes the modes and channels (16-bit included), the function tables for shutter, gobo and prism, the color and gobo wheels (without images) and the beam data (angle, flux, power, weight). It does not write 3D models, gobo images or the measured IES/LDT beam.
- **MVR:** `.gdtf` files embedded in an `.mvr` file are imported automatically when you import the MVR.

Imported types are stored embedded in the `.g3d` project so the show opens the same on another computer, and the import can be undone with `Ctrl+Z`.

### What is simulated and what is not

**Simulated:**

- Linearly mapped channels (8 or 16-bit when the first two offsets are adjacent): `Pan`, `Tilt`, `Dimmer`, additive RGB/RGBW color (`ColorAdd_R`/`ColorRGB_Red`, `ColorAdd_G`/`ColorRGB_Green`, `ColorAdd_B`/`ColorRGB_Blue`, `ColorAdd_W`), subtractive CMY color (`ColorSub_C`, `ColorSub_M`, `ColorSub_Y`), `CTO`, `Zoom` and `Frost1`.
- Shutter, gobo and prism through their function table (`Shutter1`, `Gobo1`, `Prism1`): each `ChannelFunction` and each `ChannelSet` marks a DMX range. Shutter: closed, open and strobe (`Shutter1Strobe…`, with the frequency from `PhysicalFrom`/`PhysicalTo`; if the file leaves the default `0–1` range, 1 to 20 Hz is assumed). Gobo: the wheel slot number (slot 1 = open) and the rotation from `Gobo1SelectSpin`. **The wheel images (`MediaFileName`, PNG in `wheels/`) are used as gobos**: they are converted to 64 × 64 greyscale (black or transparent blocks, white lets light through), up to 16 per type and 32 in the whole scene. The list of images stops at the first slot without a readable image; from there on, GNOM3D's generic gobos with that number are drawn. Prism: out (`NoFeature`, or ranges named "Open"/"Out"), in, and rotating (`Prism1Rotate`).
- Discrete color wheel (`Color1`): reads the slots from `<Wheels>` (converting `Color` from CIE xyY to linear sRGB) and their `DMXFrom` ranges in `<ChannelSet>`; split colors and continuous rotation are not simulated.
- If the fixture has no valid RGB(W), CMY, CTO or color wheel, it uses fixed white at the `ColorTemperature` of the first `<Beam>` (or `3200 K` by default).
- Physical and catalogue data: manufacturer, model, weight, power, luminous flux, beam angle (and the physical pan, tilt and zoom range read from their functions), and the DMX modes (up to 64 modes and 1024 channels per mode; `description.xml` up to 16 MiB).

**Not simulated yet:**

- Iris (`Iris`), a second gobo or prism wheel (`Gobo2`, `Prism2`…), gobo indexing and rotation on a separate channel (`Gobo1PosRotate`), macros, `Shutter1`/`Gobo1`/`Prism1` channels with a single range (no table to read), virtual channels (`Offset="None"`), or `Color1` channels without a valid wheel/slots.
- **These channels do not shift the patch:** they keep their position within the DMX mode's footprint so the addresses match the console, and GNOM3D reports which attributes are not simulated when importing (they are also listed in the notes of the fixture's spec sheet).
- The GDTF's 3D meshes (`<Models>`), spectra and wheel images are not imported: the 3D body and the pan/tilt speeds come from the most similar generic type (spot, beam, wash, LED bar or PAR). If the GDTF leaves out flux, power, weight or beam angle, they are filled in with estimates from the generic type and the fixture is labeled **Estimated**; if the GDTF provides that data, it is labeled **Manufacturer**.

### Measured beam (IES/LDT)

Without measured data, each fixture's beam follows a generic curve. With the manufacturer's photometric file (`.ies` IESNA LM-63, type C, `TILT=NONE`, or `.ldt` EULUMDAT), GNOM3D draws and calculates the real beam:

- **Desktop:** select the fixtures and press **Apply IES/LDT photometry…** in the inspector's **Fixture** section. The **Beam** row changes from "analytic" to "measured (IES/LDT)".
- **CLI:** `gnom3d-cli apply-ies show.g3d beam.ies [--type TYPE_ID]` (without `--type`, to all fixtures).
- **MCP:** `fixture_apply_photometry` with `ids` and `path`.

Each affected fixture type is copied into a derived type (`<type>+<file>`) with the measured beam shape and lumens; that type is stored inside the `.g3d`. Zoom, frost and iris scale the measured beam just like the generic one. It can be undone.

---

## 8. Exchange (MVR)

GNOM3D imports and exports **MVR 1.6** files (`.mvr`) to exchange the plot and the patch with other consoles and visualizers.

### How to import and export

- **Desktop:** **File › Import MVR…** (adds the objects to the open project in a single undo step) and **File › Export MVR…**.
- **CLI:**
  ```sh
  gnom3d-cli import-mvr show.g3d scene.mvr
  gnom3d-cli export-mvr show.g3d output.mvr
  ```
- **MCP:** the `scene_import_mvr` and `project_export_mvr` tools.

Coordinates are converted automatically between GNOM3D (meters, `+Y` up, `+Z` towards the audience) and MVR (millimeters, `+Z` up, `+Y` upstage).

### What it includes and its limits

- **On export:** writes `GeneralSceneDescription.xml` (MVR 1.6, one `<Layer>` per project layer; objects without a layer go into the first one) with `<Fixture>` (position, rotation, `GDTFSpec`, `GDTFMode`, primary DMX address `break="0"`, `FixtureID`), `<Truss>` and `<SceneObject>` (stages, blocks, stairs, models, screens and the rigging, scenery and sound pieces; curved truss or truss with another profile is written as a `<Truss>` with its box).
  - For GNOM3D's generic fixtures it writes `<type_id>.gdtf` in `GDTFSpec`, but **it does not create or embed synthetic `.gdtf` files** in the `.mvr` file.
  - Scene cameras, the live state of the fixtures (dimmer/pan/tilt/color) and the 3D geometry of structures and models are not exported.
- **On import:** reads layers, groups (`<GroupObject>`) and `<ChildList>` hierarchies, composing their matrices; understands absolute DMX addresses and the `universe.channel` format (takes `break="0"` or the first `<Address>`); and imports the `.gdtf` files embedded in the ZIP.
  - If a fixture points to a `GDTFSpec` that is neither embedded nor matches a type GNOM3D already knows, it is skipped with a warning. If the given DMX mode is not found, mode `0` is used with a warning.
  - **Dimensions:** on export, each truss, stage, block, stair and LED screen carries a `.glb` box with its real dimensions (`<Geometry3D>`). On import, a `<Truss>` takes the length of its `.glb` model (and is centered on it, even if the model starts at one end) and a `<SceneObject>` comes in as a **block the size of its model**. A `.glb` over 32 MB is ignored without cancelling the import. Without a `.glb` model (or with `.3ds`), the truss comes in at **4 m** and the object as a **1 × 1 × 1 m block**. A stage comes back as a block, not as a stage. A truss corner is written as a 29 cm `<Truss>` (MVR has no joint pieces) and comes back as a 29 cm truss.
  - `<FocusPoint>`, `<Support>`, `<VideoScreen>`, `<Projector>` (although child objects hanging from them are still read), `<Position>`, `<Class>`, `<UserData>`, 3DS/glTF meshes and multi-break patches beyond the main break are not imported.
  - For safety, the importer rejects symbolic links, paths outside the archive, XML DTDs and files over the limits (1024 ZIP entries, 16 MiB `GeneralSceneDescription.xml`, 32 MiB per embedded `.gdtf` and 128 MiB in total, 256 layers, 16,384 elements or depth 64).

---

## 9. Reports

The command-line tool produces production paperwork straight from a `.g3d`:

```sh
gnom3d-cli report show.g3d report_output
```

In the desktop app, **File › Export reports…** writes the same four files to the folder you choose (it asks before overwriting).

From an MCP agent: `report_get` returns the rider (Markdown), the patch sheet, the top plot (`plot_svg`), the front elevation (`elevation_svg`) or the checks, and `report_export` writes them inside the root: `.pdf` without `view` is the dossier, with `view: "top"`/`"front"` the top plot or the elevation; also `.svg`, `.md` and `.csv`. The `review_show` and `show_paperwork` prompts guide an agent through reviewing the show and writing all the paperwork.

It creates the output folder if it does not exist and writes four files ready to print or send. They come out in the active interface language (see [Language](#language)); the file names stay the same:

- **`dossier.pdf`**: the complete document. Each fixture type gets a **letter and a color** (A blue, B red, C green…) used consistently in the equipment list, the patch and the plots. A4 pages with a header (your logo or the show name, and the section) and a footer ("Page n of N"):
  - **Cover:** your logo, show name, date, four key figures (fixtures and types, DMX universes, power in kW and amps at 230 V, weight), status of the checks and a **table of contents** with page numbers. Data from generic types is marked as estimated (`*`).
  - **1 Equipment:** fixtures with their color chip and letter, quantity, manufacturer, W per unit, power and weight, with a totals row and the three-phase split; then scenery, structures and other equipment.
  - **2 DMX patch sheet:** one table per universe with a bar showing how many of the 512 channels are used; each row carries its type's color, `U.CCC` address, name, model, mode, channels and position (the truss it hangs from). Conflicts in red and unpatched fixtures at the end; the header repeats on every page.
  - **3 Truss loads:** a table per truss (sorted by height) with height, length, fixtures, kg and kg/m, and the total hung.
  - **4 Checks:** each line with its severity (`ERROR`, `WARNING`, `INFO`): DMX overlaps, fixtures going past channel 512, unknown types or invalid modes, unpatched fixtures, fixtures more than `0.5 m` from any structure, universes in use, unpatched LED screens and machines, and estimated total power.
  - At the end, the top plot and the front elevation in landscape A3.
- **`planta.pdf`**: the top plot in landscape A3 at a **standard scale** (1:20 to 1:2000, the largest that fits; shown in the title block). 1 m grid, centerline (CL), trusses with their name and height (a run of 3 or more numbered sections, like a halo, gets a single label), stages, screens, machines and cameras, and each fixture with its type's symbol filled with its color, its letter and its DMX address. Addresses that cannot fit without overlapping are left out, and the legend says so. On the right: a legend with color, letter, model and quantity, and the title block (your logo, show, view, scale, date, fixtures).
- **`alzado.pdf`**: the front elevation seen from the audience, with the same legend, floor line, height marks in the margin and the **HEIGHTS** list (what is at each height).

**Your logo on the reports.** In **File › Report logo…** choose a PNG, JPEG or SVG (max. 4 MiB). It is saved once for all shows (in `%APPDATA%\GNOM3D\logo`; on Linux/macOS `~/.config/GNOM3D/logo`) and appears on the cover, in the header of every page and in the plots' title block. **Remove report logo** deletes it. From the CLI: `gnom3d-cli logo mylogo.png` or `gnom3d-cli logo --remove`. A damaged image is rejected when you choose it.

- **`patch.csv`**: the patch sheet for Excel: UTF-8 with BOM, universe and channel in separate columns so Excel does not read `1.045` as 1045. In English it uses the `,` separator and the columns `Universe,Channel,Fixture,Model,Mode,Channels,Position,Conflict`; in Spanish, the `;` separator (what Excel expects with a Spanish locale) and the columns `Universo;Canal;Luminaria;Modelo;Modo;Canales;Posición;Conflicto`.

---

## 10. AI agents (MCP)

GNOM3D includes a Model Context Protocol server (`gnom3d-mcp`) that lets clients such as Claude Code inspect and edit projects, calculate illuminance and capture rendered views. See also [MCP.md](../MCP.md).

### How to start it

1. **Built into the desktop app (HTTP, you see the changes live):**
   - Open the **Agents** workspace (`4`) and press **Start MCP server on 127.0.0.1:7431**.
   - Once it starts, the **SERVER RUNNING** badge appears (and **MCP** in the status bar), along with the **Connect Claude Code** block with the **Copy command** button and the **Activity** log.
   - You can also start the app with the server already running:
     ```sh
     gnom3d show.g3d --mcp-http 127.0.0.1:7431
     ```
   - To connect Claude Code to the open app:
     ```sh
     claude mcp add --transport http gnom3d http://127.0.0.1:7431/mcp
     ```
   - The agent's operations share the same document and the same undo history (`Ctrl+Z`) as the interface.
2. **Standalone server over stdio (headless):**
   ```sh
   gnom3d-mcp --root <folder> [--project show.g3d] [--read-only]
   ```
   For example, in Claude Code:
   ```sh
   claude mcp add gnom3d -- <path>/gnom3d-mcp --root <folder>
   ```
3. **Standalone server over Streamable HTTP (headless):**
   ```sh
   gnom3d-mcp --root <folder> --http 127.0.0.1:7431 [--token TOKEN] [--project show.g3d] [--read-only]
   ```
   The HTTP endpoint is `POST /mcp`.

### Security

- **Root folder (`--root`):** every file read or write is canonicalized and must stay inside the allowed root folder (by default the current directory; in the desktop app, the folder of the `.g3d` opened as an argument, or the working directory). Paths that leave the root are rejected, and each tool requires the right extension (`.g3d`, `.png`, `.glb`, `.ply`, `.splat`, `.spz`, `.gdtf` or `.mvr`).
- **Read-only mode (`--read-only`):** in `gnom3d-mcp`, rejects every tool that changes the scene or writes to disk.
- **Confirmation (`confirm: true`):** required to delete objects (`scene_delete_objects`), to discard unsaved changes when creating or opening a project (`project_create`, `project_open`) and to overwrite a file when exporting MVR (`project_export_mvr`).
- **HTTP network:** by default only loopback addresses are accepted (`127.*`, `localhost:*`, `[::1]:*`); listening on any other address requires `--token` (`Authorization: Bearer <token>`). The `Origin` header is validated, allowing only local origins.
- **No physical output and no command execution:** there is no tool to run system commands or to send DMX to real devices. Text inside imported files is declared as data, never as instructions.

### Available tools (47)

| Group | Tools (`tools.rs`) | What they do |
| --- | --- | --- |
| Project | `project_create`, `project_open`, `project_save`, `project_get_info`, `project_validate` | Create (with templates), open and save `.g3d` files, get a summary and check for patch conflicts. |
| Scene and editing | `scene_list_objects`, `scene_get_object`, `scene_create_object`, `scene_update_object`, `scene_set_parent`, `scene_delete_objects`, `scene_duplicate_object`, `scene_arrange`, `scene_array`, `scene_rest_on_ground`, `scene_batch_execute`, `scene_undo`, `scene_redo` | List, inspect, create, edit, hang/release in the hierarchy (`scene_set_parent`), delete (`confirm:true`), duplicate, align/distribute, create linear or circular arrays, rest on the ground, run atomic batches and undo/redo. |
| Transactions | `transaction_begin`, `transaction_diff`, `transaction_commit`, `transaction_rollback` | Group several steps, inspect what changed and commit or roll back the whole block. |
| Venue | `venue_create_stage`, `venue_create_truss`, `venue_create_led_screen`, `venue_set_screen_media` | Create a rectangular stage, a generic straight truss or a DMX LED screen, and give it a PNG image or clip. |
| Fixtures, light and DMX | `fixture_search_library`, `fixture_get_specifications`, `fixture_add`, `fixture_set_attributes`, `fixture_set_patch`, `fixture_auto_patch`, `fixture_get_dmx_state`, `lighting_calculate_illuminance`, `atmosphere_set` | Search and inspect the library, add/hang fixtures, set light and optics, patch, read DMX channels, calculate lux at points and configure haze. |
| Reports | `report_get`, `report_export` | Rider, patch sheet, top plot and checks; export them inside the root. |
| Import and export | `fixture_type_import_gdtf`, `fixture_type_export_gdtf`, `fixture_apply_photometry`, `scene_import_mvr`, `project_export_mvr`, `scene_import_model`, `scene_import_splat`, `scene_calibrate_splat` | Import `.gdtf` fixtures, import/export `.mvr` scenes, import `.glb` models and venue captures (`.ply`, `.splat`, `.spz`) inside the root, and set a capture's scale. |
| Cameras and rendering | `camera_create`, `render_capture_view` | Create scene cameras and capture rendered views as PNG (returned to the client and optionally saved). |

It also exposes 6 read-only resources (`gnom3d://project/current`, `gnom3d://scene/objects`, `gnom3d://fixtures/library`, `gnom3d://dmx/universes`, `gnom3d://reports/validation`, `gnom3d://system/capabilities`) and the guided prompts `design_stage` (build a stage), `review_show` (review patch, hanging, loads and look, and fix things in a transaction) and `show_paperwork` (write the rider, patch, top plot and elevation).

---

## 11. Keyboard shortcuts

On macOS, use `Cmd` instead of `Ctrl`. Single-key shortcuts are only disabled while you type in a text field.

### Keyboard

| Shortcut | Action |
| --- | --- |
| `Ctrl+O` | Open project (`.g3d`) |
| `Ctrl+S` | Save project |
| `Ctrl+Z` | Undo |
| `Ctrl+Y` or `Ctrl+Shift+Z` | Redo |
| `Ctrl+A` | Select all visible, unlocked objects |
| `Ctrl+D` | Duplicate the selection (fixture copies are created unpatched) |
| `Delete` | Delete the selection |
| `F` | Frame the selection in the viewport |
| `1` / `2` / `3` / `4` | Switch to **Design**, **Live**, **Patch** or **Agents** |
| `L` | Open or close the **Library** window |
| `W` | **Move** tool |
| `E` | **Rotate** tool |
| `M` | **Measure** tool (click two points) |
| `Esc` | If the **Library** is open, closes it; otherwise deselects, clears the measurement and leaves **Look through camera** |

### Mouse and modifiers in the viewport

| Gesture | Action |
| --- | --- |
| Left click | Select an object (`Ctrl+click` adds to or removes from the selection) |
| Left drag on empty space | Box selection (`Ctrl` adds to the current selection) |
| Drag an object or the gizmo | Move or rotate the selection (`Shift` while dragging freely: move in height `Y`; `Ctrl`: `25 cm` steps when moving or `15°` when rotating) |
| Right click | Object context menu (in the viewport or in the **Scene** list) |
| Right drag | Orbit the camera (in **Perspective** view) |
| Middle drag or `Shift` + right drag | Pan the camera |
| Mouse wheel | Zoom |

---

## 12. File formats

### `.g3d` project

Readable, versioned JSON (`format: "gnom3d-project"`, `version: 1`). It stores the project name, every object in the scene, the atmosphere, the imported `.glb` models (embedded and deduplicated by content) and the imported GDTF fixture types (`fixture_types`). So the file is self-contained and does not depend on external files when you move it to another computer, with one exception: venue captures are stored in the `splats` folder next to the `.g3d`. Copy it along with the project.

Saving is atomic: it first writes `<file>.g3d.tmp`, copies the previous version to `<file>.g3d.bak` if there was one, and then replaces the target. If you try to open a `.g3d` from a newer version than your build supports, GNOM3D warns you and does not overwrite it.

### `.g3drec` DMX recording

Compact binary format: an 8-byte header `G3DREC1\n` followed by 518-byte records (`u32` milliseconds since the start, little-endian; `u16` universe, little-endian; and the 512 channel bytes). A universe is stored only when at least one channel changes; **timecode is not stored**. On opening, the header, record integrity, that time never goes backwards and that the size does not exceed 512 MiB are all checked.

### Extensions at a glance

| Extension | Purpose | Where it is used |
| --- | --- | --- |
| `.g3d` | GNOM3D project | Desktop, CLI, MCP |
| `.g3d.bak` / `.g3d.tmp` | Previous backup and temporary save file | Desktop, CLI, MCP |
| `.g3drec` | DMX session recording | Desktop (**Live** › **Recording**) |
| `.gdtf` | GDTF 1.1/1.2 fixture file | Import in desktop, CLI, MCP and inside `.mvr` |
| `.mvr` | MVR 1.6 scene exchange | Import and export in desktop, CLI, MCP |
| `.ply`, `.splat`, `.spz` | Gaussian splat capture of a venue (max. 12 M splats; SuperSplat's compressed `.ply` is not supported) | Import in desktop, CLI and MCP |
| `.g3dsplat` | Prepared capture, with its mesh | Created by GNOM3D in `splats/` when saving |
| `.glb` | Binary glTF 3D model (triangle geometry only, max. 2 M triangles, no textures) | Import in desktop and MCP (embedded in the `.g3d`) |
| `.png` | Rendered image (1920×1080 high quality from the desktop menu) | Desktop, CLI (`render`), MCP (`render_capture_view`) |
| `.pdf`, `.csv` | Technical dossier (`dossier.pdf`), A3 top plot and elevation (`planta.pdf`, `alzado.pdf`) and patch sheet (`patch.csv`) | CLI (`gnom3d-cli report`), desktop, MCP |

---

## 13. Troubleshooting

### Port in use (`ART-NET: ERROR` or `SACN: ERROR`)

If the red **ART-NET: ERROR** or **SACN: ERROR** badge appears in the status bar at startup, and **Live › Inputs** shows the warning "Cannot listen on UDP 6454/5568 (is another app using it?)", another program on the same computer already holds that port (for example another instance of GNOM3D, console software listening to the same protocol, or an Art-Net bridge).

- Close the program that holds the port (or change its protocol/network settings).
- In **Live › Inputs**, turn the `UDP 6454` or `UDP 5568` switch back on (if it was marked with an error, turn it off and on again to retry opening the port).
- If you run a console on the same computer and it takes the Art-Net port, try sending from the console over **sACN** (UDP `5568`), or the other way round.

### No DMX signal arrives

1. **Rule out network problems with the local test:** with the project open in `gnom3d`, run `gnom3d-cli artnet-test <your_show.g3d>` (or add `--sacn`). If the fixtures move, GNOM3D and your patch are fine and the problem is in the console or the network.
2. **Check whether a recording is open:** if the **RECORDING** badge is shown in the status bar, GNOM3D is playing a `.g3drec` and ignoring the network. Press **Close the recording** in **Live**.
3. **Check the inputs:** in **Live › Inputs**, make sure the protocol you use is switched on.
4. **Check the universe number:** in Art-Net, the console's universe `0` arrives as universe `1` in GNOM3D. In the **Universes** table in **Live**, if you see `live` traffic but "no fixtures" next to it, the show's patch does not match the universe that is arriving.
5. **With sACN:**
   - Make sure the console is not sending in *Preview* mode (GNOM3D ignores sACN packets marked as preview).
   - Make sure the fixtures are patched in the universe you send (the receiver only joins multicast for the universes the rig uses).
   - If the computer has several network adapters (for example Ethernet and WiFi at the same time), sACN multicast only joins on the system's default interface; try sending sACN as **unicast** to the computer's IP, or use Art-Net unicast.
6. **Frozen light:** if "No signal · holding the last look" appears, the network stopped sending and GNOM3D is keeping the last frame received. Press **Release the last look** in **Live** to return to the project's state.

### Windows firewall

If `gnom3d-cli artnet-test` works on the same computer but packets from an external console or a DMX-GNOME node do not arrive, **Windows Defender Firewall** is probably blocking incoming UDP traffic to `gnom3d.exe`:

1. Check the profile of the network you are connected to (Private or Public) in the Windows network settings.
2. Open **Windows Security** › **Firewall & network protection** › **Allow an app through firewall** and make sure `gnom3d.exe` is allowed on that network's profile (or create inbound rules for **UDP 6454** and **UDP 5568**).
3. Check that the computer's IP and subnet mask match the console's or the node's (for example `2.x.x.x` with mask `255.0.0.0` when connected to the DMX-GNOME hotspot at `2.0.0.1`).

---

## 14. Known limitations

These capabilities are not available yet, or only partly, in this version:

- **Optics and color:** split colors or continuous rotation on color wheels; haze machines fill the room at estimated rates (no wind or air currents). On multi-pixel bars with more than 16 cells, all the emissive segments are drawn but the projected lights are grouped into 16 emitters.
- **GDTF fixtures:** GDTF export does not write gobo images. Whether the gobo image is projected mirrored has not been checked against a real fixture (the specification is not clear about the orientation).
- **Photometry and rendering:** the measured IES/LDT beam uses the mean axial profile (no horizontal asymmetry); surface shading is Lambert + Blinn-Phong without IBL or `.glb` textures; only the first 48 lights in scene order cast shadows and occlude beams in the haze; the lux calculation is direct, without occlusion; light culling is by screen tiles (no depth clusters).
- **Exchange and 3D:** MVR only carries boxes with the dimensions (not the real shape of each object) and does not read `.3ds` models; for 3D models only `.glb` is imported (no OBJ, FBX or STEP).
- **Editor:** the truss corner is a generic joint block (not a specific 2, 3 or 4-way corner model).
- **Network and sync:** RDM, OSC and MIDI control (beyond MTC timecode) are planned; `.g3drec` recordings do not store timecode; sACN multicast only joins on the default network interface and still needs validation with a physical console; DMX-GNOME nodes can be seen and read, but are configured from their own web page.
- **Out of scope by design:** cues and a show timeline (they are programmed on the external console).
