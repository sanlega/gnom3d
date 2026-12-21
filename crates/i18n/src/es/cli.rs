//! Spanish for the text of `apps/cli` and the `gnom3d-mcp` binary.

pub(crate) static ES: &[(&str, &str)] = &[
    // apps/cli/src/main.rs
    (
        "gnom3d-cli — GNOM3D command line

USAGE:
  gnom3d-cli new <file.g3d> [--template empty|concert|theatre|club|arena|outdoor] [--fixtures N] [--name NAME]
  gnom3d-cli info <file.g3d>
  gnom3d-cli validate <file.g3d>
  gnom3d-cli render <file.g3d> <out.png> [--width W] [--height H] [--quality Q] [--mode work|realistic|lux_map|clay|wireframe|beams_only|path_traced]
                    [--eye x,y,z] [--target x,y,z] [--exposure E] [--spp N]
                    [--tonemap aces|agx|neutral] [--auto-exposure] [--no-taa]
                    [--no-ssao] [--no-ssgi] [--no-ssr]   (also on bench)
                    [--no-denoise] [--white-balance K] [--contrast C] [--saturation S] [--vignette V] [--ae-comp EV]
  gnom3d-cli bench [--fixtures 100,500] [--frames N] [--width W] [--height H] [--quality Q] [--mode M]
  gnom3d-cli bench --show <file.g3d> [--camera NAME] [--frames N] [--width W] [--height H] [--quality Q] [--mode M] [--out PNG]
                    [--no-ssao] [--no-ssgi] [--no-ssr]
  gnom3d-cli artnet-test <file.g3d> [--sacn] [--target 127.0.0.1:6454|5568] [--seconds S]
  gnom3d-cli report <file.g3d> <out_dir>
  gnom3d-cli logo <logo.png|.jpg|.svg> | --remove   (logo printed on every report)
  gnom3d-cli import-gdtf <file.g3d> <fixture.gdtf>
  gnom3d-cli apply-ies <file.g3d> <beam.ies|.ldt> [--type TYPE_ID]
  gnom3d-cli export-mvr <file.g3d> <out.mvr>
  gnom3d-cli export-gdtf <type-id> <out.gdtf> [--project file.g3d]
  gnom3d-cli import-mvr <file.g3d> <in.mvr>
  gnom3d-cli import-splat <file.g3d> <capture.ply|.splat|.spz> [--scale METRES_PER_UNIT] [--at x,y,z]
  gnom3d-cli rest <file.g3d> [--only NAME_OR_LAYER_PART] [--together]   (stand objects on the ground under them)

Quality: ultra_low | low | medium | high | ultra",
        "gnom3d-cli — línea de comandos de GNOM3D

USO:
  gnom3d-cli new <archivo.g3d> [--template empty|concert|theatre|club|arena|outdoor] [--fixtures N] [--name NOMBRE]
  gnom3d-cli info <archivo.g3d>
  gnom3d-cli validate <archivo.g3d>
  gnom3d-cli render <archivo.g3d> <salida.png> [--width W] [--height H] [--quality Q] [--mode work|realistic|lux_map|clay|wireframe|beams_only|path_traced]
                    [--eye x,y,z] [--target x,y,z] [--exposure E] [--spp N]
                    [--tonemap aces|agx|neutral] [--auto-exposure] [--no-taa]
                    [--no-ssao] [--no-ssgi] [--no-ssr]   (también en bench)
                    [--no-denoise] [--white-balance K] [--contrast C] [--saturation S] [--vignette V] [--ae-comp EV]
  gnom3d-cli bench [--fixtures 100,500] [--frames N] [--width W] [--height H] [--quality Q] [--mode M]
  gnom3d-cli bench --show <archivo.g3d> [--camera NOMBRE] [--frames N] [--width W] [--height H] [--quality Q] [--mode M] [--out PNG]
                    [--no-ssao] [--no-ssgi] [--no-ssr]
  gnom3d-cli artnet-test <archivo.g3d> [--sacn] [--target 127.0.0.1:6454|5568] [--seconds S]
  gnom3d-cli report <archivo.g3d> <carpeta_salida>
  gnom3d-cli logo <logo.png|.jpg|.svg> | --remove   (logo impreso en todos los informes)
  gnom3d-cli import-gdtf <archivo.g3d> <foco.gdtf>
  gnom3d-cli apply-ies <archivo.g3d> <haz.ies|.ldt> [--type ID_DE_TIPO]
  gnom3d-cli export-mvr <archivo.g3d> <salida.mvr>
  gnom3d-cli export-gdtf <id-de-tipo> <salida.gdtf> [--project archivo.g3d]
  gnom3d-cli import-mvr <archivo.g3d> <entrada.mvr>
  gnom3d-cli import-splat <archivo.g3d> <captura.ply|.splat|.spz> [--scale METROS_POR_UNIDAD] [--at x,y,z]
  gnom3d-cli rest <archivo.g3d> [--only PARTE_DE_NOMBRE_O_CAPA] [--together]   (apoya los objetos en el suelo que tienen debajo)

Calidad: ultra_low | low | medium | high | ultra",
    ),
    ("error: {e}", "error: {e}"),
    ("{name}: invalid number '{v}'", "{name}: número no válido '{v}'"),
    ("bad vector '{s}'", "vector no válido '{s}'"),
    ("expected x,y,z, got '{s}'", "se esperaba x,y,z y se recibió '{s}'"),
    ("unknown quality '{q}'", "calidad desconocida '{q}'"),
    ("unknown mode '{m}'", "modo desconocido '{m}'"),
    ("unknown tone mapper '{m}' (aces | agx | neutral)", "tone mapper desconocido '{m}' (aces | agx | neutral)"),
    ("unknown template '{t}'", "plantilla desconocida '{t}'"),
    ("Untitled show", "Show sin título"),
    ("created {path}", "creado {path}"),
    ("imported {id}", "importado {id}"),
    ("{n} fixtures now use {types}", "{n} luminarias usan ahora {types}"),
    ("unknown fixture type {id}", "tipo de luminaria desconocido {id}"),
    ("wrote {out}", "escrito {out}"),
    ("imported {n} objects", "importados {n} objetos"),
    ("Venue", "Recinto"),
    (
        "imported {splats} splats, proxy of {triangles} triangles, in {s} s",
        "importados {splats} splats, proxy de {triangles} triángulos, en {s} s",
    ),
    ("{n} objects on the ground, in {s} s", "{n} objetos apoyados en el suelo, en {s} s"),
    ("name: {name}\nformat: {format} v{version}", "nombre: {name}\nformato: {format} v{version}"),
    (
        "objects: {n} (stages {stages}, trusses {trusses}, truss corners {corners}, fixtures {fixtures}, LED screens {screens}, blocks {blocks}, haze machines {haze})",
        "objetos: {n} (escenarios {stages}, truss {trusses}, esquinas de truss {corners}, luminarias {fixtures}, pantallas LED {screens}, bloques {blocks}, máquinas de haze {haze})",
    ),
    ("patched universes: {list}", "universos parcheados: {list}"),
    ("atmosphere: density {d} /m, g {g}", "atmósfera: densidad {d} /m, g {g}"),
    ("{p} patch issue(s), {h} hierarchy issue(s)", "{p} problema(s) de patch, {h} problema(s) de jerarquía"),
    (
        "wrote {out} ({w}x{h}), {lights} active lights, {calls} draw calls",
        "escrito {out} ({w}x{h}), {lights} luces activas, {calls} draw calls",
    ),
    ("{n} samples per pixel in {s} s ({rate} spp/s)", "{n} muestras por píxel en {s} s ({rate} spp/s)"),
    ("bad count '{s}'", "cantidad no válida '{s}'"),
    ("sending {protocol} to {target} for {seconds} s (Ctrl+C to stop)", "enviando {protocol} a {target} durante {seconds} s (Ctrl+C para parar)"),
    ("no camera named '{name}'", "no hay ninguna cámara llamada '{name}'"),
    ("no config folder (APPDATA/HOME)", "no hay carpeta de configuración (APPDATA/HOME)"),
    ("logo removed", "logo quitado"),
    ("logo saved to {path}", "logo guardado en {path}"),
    ("cannot create {path}: {e}", "no se puede crear {path}: {e}"),
    ("cannot write {path}: {e}", "no se puede escribir {path}: {e}"),
];
