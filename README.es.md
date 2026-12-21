<p align="center">
  <img src="assets/wordmark.svg" alt="GNOM3D — diseño y visualización de iluminación escénica" width="520">
</p>

<p align="center">
  <b>Diseña, visualiza y documenta espectáculos en 3D — nativo, rápido y sin conexión.</b><br>
  Un visualizador de iluminación escrito en Rust: monta el recinto, cuelga aparatos reales, mira cómo los mueve tu
  mesa por Art-Net o sACN, saca renders fotorrealistas e imprime la documentación.
</p>

<p align="center">
  <a href="https://github.com/sanlega/gnom3d/releases/latest"><img alt="Última versión" src="https://img.shields.io/badge/versión-v1.0.0-eb601a"></a>
  <img alt="Plataformas" src="https://img.shields.io/badge/plataformas-Windows%20·%20macOS%20·%20Linux-1a1a1d">
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.90%2B-1a1a1d?logo=rust">
  <a href="#licencia"><img alt="Licencia" src="https://img.shields.io/badge/licencia-MIT%20OR%20Apache--2.0-1a1a1d"></a>
</p>

<p align="center">
  <a href="README.md">English</a> · <b>Español</b>
</p>

<p align="center">
  <img src="docs/images/hero-photorealistic.jpg" alt="Escenario de festival al aire libre renderizado en modo Fotorrealista: cabezas móviles, wash y spots atravesando la niebla sobre el público" width="100%">
  <br><sub>El festival de <code>shows/festival.g3d</code>, con el path tracer integrado (256 muestras, 1920 × 1080).</sub>
</p>

---

GNOM3D forma parte del ecosistema **DMX-GNOME**. Es un **visualizador, no una mesa**: el DMX viene de fuera (tu mesa
de luces, DMX-GNOME o cualquier fuente Art-Net / sACN) y GNOM3D enseña en tiempo real lo que haría el montaje.
Todo funciona en local, en tu equipo. Conectar un agente de IA mediante el servidor
[Model Context Protocol](https://modelcontextprotocol.io) integrado es opcional.

> La interfaz, los informes y la línea de comandos están en **inglés y castellano** (*Ver › Idioma*).
> En este README los nombres de menús y botones aparecen como en la interfaz en castellano.

## Contenido

- [Lo más destacado](#lo-más-destacado)
- [Capturas](#capturas)
- [Descarga](#descarga)
- [Primeros pasos](#primeros-pasos)
- [Render](#render)
- [Entrada en directo](#entrada-en-directo)
- [Informes y documentación](#informes-y-documentación)
- [Agentes de IA (MCP)](#agentes-de-ia-mcp)
- [Línea de comandos](#línea-de-comandos)
- [Compilar desde el código](#compilar-desde-el-código)
- [Idioma](#idioma)
- [Seguridad](#seguridad)
- [Documentación](#documentación)
- [Estructura del proyecto](#estructura-del-proyecto)
- [Licencia](#licencia)

## Lo más destacado

**Monta el recinto**
- Escenarios, truss (cuadrado, triangular, plano, tubo, curvo y círculos) con imán entre extremos y esquinas, torres
  ground support, motores de cadena, escaleras, tarimas, paredes, rampas, barandillas, vallas, aforos, cortinas, line
  arrays y altavoces, carpas y más — todo paramétrico.
- Plantillas de recinto (concierto, teatro, club, arena, exterior), capas, jerarquías padre/hijo (cuelga aparatos de un
  truss y se mueven con él), alinear, repartir, arrays lineales y circulares, edición numérica en m/cm/mm/ft/in,
  deshacer/rehacer para todo y autoguardado con recuperación.
- Importa modelos **GLB**, escenas **MVR** y **capturas gaussian splat** de lugares reales (`.ply`, `.splat`, `.spz`):
  los aparatos las iluminan y su malla proxy hace sombra. Los objetos se pueden apoyar en suelo irregular.
- **Público** de pie de hasta 2.000 personas, con alturas, poses y ropa variadas.

**Cuelga aparatos reales**
- Biblioteca de **479 tipos reales de 98 marcas** (de la [Open Fixture Library](https://open-fixture-library.org)),
  más tipos genéricos estimados, con vista previa 3D y ficha técnica. Cuélgalos de un truss con un clic.
- Importa y exporta **GDTF**, fotometría medida **IES / LDT**, modos DMX, pan/tilt de 16 bits, ruedas de color, CMY,
  CTO, gobos (procedurales e imágenes GDTF), prismas, iris, frost, estrobo, barras multipíxel y **pantallas LED**
  movidas por DMX que también reproducen imágenes y clips.
- Fotometría real: candelas a partir de lúmenes, flujo conservado al hacer zoom, ley del inverso del cuadrado, cálculo de
  lux y modo de render **mapa de lux**. Los datos estimados siempre se marcan como tales.

**Míralo**
- Motor wgpu nativo con haces volumétricos (intersección analítica rayo–cono, dispersión simple, Beer–Lambert,
  Henyey–Greenstein), sombras que también recortan la niebla, bloom HDR, TAA y tone mappers a elegir.
- **Ventana de render realista** (tecla <kbd>R</kbd>) con seis modos, entre ellos un **path tracer** progresivo que usa
  ray tracing por hardware si la GPU lo admite (NVIDIA, AMD, Apple Silicon) y un BVH por software en el resto.
- Niebla global, volúmenes de niebla locales, máquinas de humo que llenan la sala con el tiempo, humo bajo y viento.

**Úsalo en directo y documéntalo**
- Entrada Art-Net y sACN desde el arranque (solo recepción), merge HTP/LTP, prioridades sACN, mantener el último estado
  si se pierde la señal, grabación y reproducción de DMX, timecode Art-Net / MIDI / LTC y audio del show sincronizado.
- **Dosier PDF** listo para imprimir con material, hoja de patch DMX, comprobaciones, planta A3 y alzado frontal con tu
  logo, además de un CSV de patch para Excel.
- **Servidor MCP con 47 herramientas** para que un agente de IA monte, revise, ilumine, renderice y documente un show.

## Capturas

<table>
  <tr>
    <td width="50%"><img src="docs/images/ui-design.jpg" alt="Espacio Diseño con el árbol de escena, la vista y el inspector"><br><sub><b>Diseño</b> — árbol de escena, vista 3D e inspector.</sub></td>
    <td width="50%"><img src="docs/images/ui-render-window.jpg" alt="Ventana de render realista con punto de vista, exposición, color y efectos de lente"><br><sub><b>Render realista</b> (<kbd>R</kbd>) — exposición, balance de blancos, looks y efectos de lente.</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/ui-library.jpg" alt="Biblioteca con fichas 3D de aparatos y una vista previa giratoria"><br><sub><b>Biblioteca</b> (<kbd>L</kbd>) — aparatos, estructuras y modelos con vista previa 3D.</sub></td>
    <td width="50%"><img src="docs/images/ui-patch.jpg" alt="Espacio Patch con la lista de aparatos, direcciones y monitor DMX"><br><sub><b>Patch</b> — direcciones, auto-patch, solapes y monitor DMX.</sub></td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/images/ui-live.jpg" alt="Espacio En vivo con entradas Art-Net y sACN, timecode, grabación, merge y universos"><br><sub><b>En vivo</b> — entradas, timecode, grabación, merge, nodos y estado de cada universo.</sub></td>
  </tr>
</table>

<sub>Las capturas muestran la interfaz en inglés; en castellano es idéntica.</sub>

## Descarga

Los binarios de cada versión están en la [página de Releases](https://github.com/sanlega/gnom3d/releases/latest):

| Plataforma | Archivo | Notas |
|---|---|---|
| Windows 10/11 (x86_64) | `gnom3d-v1.0.0-windows-x86_64.zip` | Descomprime y ejecuta `gnom3d.exe`. SmartScreen puede avisar de una app sin firmar: *Más información › Ejecutar de todas formas*. |
| macOS 13+ (Apple Silicon) | `gnom3d-v1.0.0-macos-aarch64.tar.gz` | Los binarios no están notarizados: tras extraer, ejecuta una vez `xattr -dr com.apple.quarantine gnom3d-*`. |
| Linux (x86_64) | `gnom3d-v1.0.0-linux-x86_64.tar.gz` | glibc 2.35 o superior (Ubuntu 22.04+, Debian 12+, Fedora 36+). Necesita drivers Vulkan y ALSA. |

Cada archivo trae los tres programas — `gnom3d` (aplicación), `gnom3d-cli` (línea de comandos) y `gnom3d-mcp`
(servidor MCP) — más el README y las licencias. Comprueba las descargas con `SHA256SUMS.txt`:

```sh
shasum -a 256 -c SHA256SUMS.txt --ignore-missing      # macOS
sha256sum -c SHA256SUMS.txt --ignore-missing          # Linux
```

```powershell
Get-FileHash .\gnom3d-v1.0.0-windows-x86_64.zip -Algorithm SHA256   # Windows: compáralo con SHA256SUMS.txt
```

## Primeros pasos

1. Abre `gnom3d`. Arranca con una plantilla de concierto, o pásale un show: `gnom3d shows/festival.g3d`.
2. Pulsa <kbd>L</kbd> para abrir la **Biblioteca** y añadir aparatos, estructuras o modelos. Selecciona antes un truss
   para colgarlos de él.
3. Mueve las cosas con el ratón; los valores exactos se ponen en el **Inspector** de la derecha.
4. Pasa a **Patch** (<kbd>3</kbd>) y pulsa **Patchear los que faltan**.
5. Apunta tu mesa a este equipo por Art-Net o sACN y abre **En vivo** (<kbd>2</kbd>) para ver cómo la sigue el montaje.
6. Pulsa <kbd>R</kbd> para el render realista y luego **Archivo › Exportar informes…** para la documentación.

| Atajo | Acción | Atajo | Acción |
|---|---|---|---|
| Clic / Ctrl+clic | Seleccionar / añadir a la selección | <kbd>W</kbd> / <kbd>E</kbd> | Gizmo mover / rotar |
| Arrastrar en vacío | Selección por caja | <kbd>G</kbd> | Apoyar en el suelo |
| Arrastrar + Shift / Ctrl | Cambiar altura / rejilla de 25 cm | <kbd>M</kbd> | Medir |
| Arrastrar con botón derecho | Orbitar | <kbd>F</kbd> | Encuadrar todo |
| Botón central o Shift+derecho | Desplazar | <kbd>L</kbd> / <kbd>R</kbd> | Biblioteca / render realista |
| Rueda | Zoom | <kbd>1</kbd>–<kbd>4</kbd> | Diseño / En vivo / Patch / Agentes |

El [manual de usuario](docs/MANUAL.es.md) explica cada panel y opción.

## Render

<p align="center">
  <img src="docs/images/render-modes.jpg" alt="El mismo festival en seis modos: Fotorrealista, Realista, Lux, Arcilla, Haces y Alambre" width="100%">
</p>

| Modo | Para qué sirve |
|---|---|
| **Fotorrealista** | Path tracing progresivo con iluminación global, sombras suaves y niebla. Usa ray tracing por hardware si lo hay; un denoiser lo mantiene limpio mientras orbitas. |
| **Realista** | El aspecto en tiempo real: render HDR forward con haces volumétricos, sombras, AO/GI/reflejos en pantalla, bloom y TAA. |
| **Lux** | Iluminancia en cada superficie con las luces del show, sombras y gobos, en una escala fija de 10–10 000 lx. |
| **Arcilla** | Materiales neutros para juzgar luz y sombra sin color. |
| **Haces** | Solo los haces en la niebla, para leer posiciones y enfoques. |
| **Alambre** | La estructura, para revisar geometría y gálibos. |

La vista tiene además un **modo trabajo** rápido con luz de trabajo que ignora la niebla y el DMX. Los perfiles gráficos
van de *Mínima* a *Ultra*; en una GPU de sobremesa el motor mueve 1.000 luces a 1080p en unos 7 ms
(ver [PERFORMANCE.es.md](PERFORMANCE.es.md)).

## Entrada en directo

GNOM3D escucha **Art-Net** (UDP 6454) y **sACN / E1.31** (UDP 5568, unicast y multicast) desde que arranca y lleva cada
universo al montaje patcheado.

- Varias fuentes por universo se mezclan en HTP o LTP; mandan las prioridades sACN y Art-Net cuenta como prioridad 100.
- Si la red deja de enviar, el último estado se mantiene — como un nodo DMX-GNOME — hasta que lo sueltes.
- Graba una sesión con la mesa (`.g3drec`) y reprodúcela después sin ella, con pista WAV si quieres.
- El timecode entrante (Art-Net, MIDI MTC, SMPTE LTC) aparece en la barra de estado.
- Los nodos Art-Net (ArtPoll) y DMX-GNOME (mDNS) se descubren en modo solo lectura.
- ¿Sin mesa a mano? `gnom3d-cli artnet-test show.g3d` (o `--sacn`) envía un patrón de prueba a la app.

## Informes y documentación

<p align="center">
  <img src="docs/images/report-dossier.jpg" alt="Cuatro páginas del dosier PDF: portada con resumen, lista de material, escenografía y hoja de patch DMX" width="100%">
</p>

**Archivo › Exportar informes…** (o `gnom3d-cli report show.g3d salida/`) genera:

- `dossier.pdf` — dosier de iluminación A4: portada con resumen e índice, listas de material y escenografía, hoja de
  patch DMX por universo, comprobaciones (solapes, aparatos sin patch, carga colgada por truss), color por tipo de
  aparato y tu logo.
- `planta.pdf` y `alzado.pdf` — planta de iluminación y alzado frontal A3 a escala normalizada, con leyenda y cajetín.
- `patch.csv` — la hoja de patch para hojas de cálculo (separada por punto y coma en castellano, por comas en inglés).
- También hay rider técnico en Markdown y planos SVG (desde la CLI y el MCP).

<p align="center">
  <img src="docs/images/report-plan.jpg" alt="Alzado frontal A3 del festival con símbolos de aparatos, leyenda, alturas y cajetín" width="80%">
</p>

## Agentes de IA (MCP)

El servidor `gnom3d-mcp` ofrece **47 herramientas**, recursos y prompts para que un agente de IA cree proyectos, monte
recintos, añada y patchee aparatos, fije estados, calcule lux, capture renders y exporte informes. Funciona sin ventana
(stdio o HTTP) o dentro de la aplicación, donde el agente edita el show que estás viendo.

```sh
# Dentro de la app: espacio Agentes › Iniciar servidor MCP, o al arrancarla
gnom3d shows/festival.g3d --mcp-http 127.0.0.1:7431
claude mcp add --transport http gnom3d http://127.0.0.1:7431/mcp

# Sin ventana, por stdio
claude mcp add gnom3d -- /ruta/a/gnom3d-mcp --root /ruta/a/shows
```

Las rutas quedan limitadas a una carpeta raíz, borrar exige `confirm: true`, todo cambio se puede deshacer y se agrupa
en transacciones, y por HTTP solo escucha en loopback salvo que configures un token. Detalles en [MCP.es.md](MCP.es.md).

## Línea de comandos

`gnom3d-cli` hace todo lo que no necesita ventana:

| Comando | Para qué |
|---|---|
| `new <show.g3d> [--template concert\|theatre\|club\|arena\|outdoor] [--fixtures N]` | Crear un show |
| `info` / `validate <show.g3d>` | Resumen / comprobaciones de coherencia |
| `render <show.g3d> <salida.png> [--mode path_traced\|realistic\|lux_map\|clay\|wireframe\|beams_only] [--spp N]` | Renderizar una imagen |
| `report <show.g3d> <carpeta>` | Dosier PDF, planta, alzado y CSV de patch |
| `import-gdtf`, `export-gdtf`, `import-mvr`, `export-mvr`, `apply-ies`, `import-splat` | Intercambio |
| `artnet-test <show.g3d> [--sacn]` | Enviar un patrón de prueba a la app |
| `bench [--fixtures 100,500,1000] [--show <archivo>]` | Medir rendimiento |
| `rest <show.g3d> [--together]` | Apoyar objetos en el suelo que tienen debajo |
| `logo <logo.png\|.svg>` / `logo --remove` | Logo impreso en todos los informes |

Ejecuta `gnom3d-cli` sin argumentos para ver el uso completo.

## Compilar desde el código

Requisitos: [Rust](https://rustup.rs) 1.90 o superior y una GPU con Vulkan, Metal o DirectX 12.
En Debian/Ubuntu instala además:

```sh
sudo apt install build-essential pkg-config libasound2-dev libssl-dev libxkbcommon-dev libwayland-dev \
  libx11-dev libxi-dev libxcursor-dev libxrandr-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev
```

```sh
git clone https://github.com/sanlega/gnom3d.git && cd gnom3d
cargo run --release -p gnom3d                                   # aplicación
cargo run --release -p gnom3d -- shows/festival.g3d             # abrir un show
cargo run --release -p gnom3d-cli -- render shows/festival.g3d vista.png --mode path_traced --spp 256
cargo run --release -p gnom3d-mcp -- --root .                    # servidor MCP por stdio
```

Antes de enviar cambios pasa `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`
y `cargo test --workspace` (los tests de GPU imprimen `SKIPPED` si no hay adaptador). Las convenciones están en
[AGENTS.es.md](AGENTS.es.md) y [STYLE.es.md](STYLE.es.md).

## Idioma

La interfaz, los informes y la línea de comandos están en **inglés** y **castellano**. GNOM3D sigue el idioma del sistema
(inglés para cualquier otro) y puedes cambiarlo en **Ver › Idioma**; la elección se recuerda. Con `GNOM3D_LANG=en` o
`GNOM3D_LANG=es` se fuerza uno. Todo el texto visible pasa por el crate `gnom3d-i18n` y un test comprueba que cada texto
tiene su traducción.

## Seguridad

GNOM3D arranca como una simulación aislada: **nada en él transmite DMX a equipos reales**. Art-Net y sACN solo se
reciben. El emisor de prueba de la CLI apunta a loopback por defecto. El servidor MCP limita las rutas a una carpeta
raíz, pide confirmación antes de borrar y por HTTP solo escucha en loopback salvo que se configure un token.

## Documentación

| | Español | English |
|---|---|---|
| Manual de usuario | [docs/MANUAL.es.md](docs/MANUAL.es.md) | [docs/MANUAL.md](docs/MANUAL.md) |
| Matriz de funciones (qué está verificado) | [FEATURES.es.md](FEATURES.es.md) | [FEATURES.md](FEATURES.md) |
| Servidor MCP | [MCP.es.md](MCP.es.md) | [MCP.md](MCP.md) |
| Arquitectura | [ARCHITECTURE.es.md](ARCHITECTURE.es.md) | [ARCHITECTURE.md](ARCHITECTURE.md) |
| Rendimiento | [PERFORMANCE.es.md](PERFORMANCE.es.md) | [PERFORMANCE.md](PERFORMANCE.md) |
| Hoja de ruta | [ROADMAP.es.md](ROADMAP.es.md) | [ROADMAP.md](ROADMAP.md) |
| Guía de estilo de la interfaz | [STYLE.es.md](STYLE.es.md) | [STYLE.md](STYLE.md) |
| Historial de cambios | [CHANGELOG.es.md](CHANGELOG.es.md) | [CHANGELOG.md](CHANGELOG.md) |
| Decisiones de diseño (ADR) | [docs/adr](docs/adr) (`*.es.md`) | [docs/adr](docs/adr) |
| Recursos de terceros | [ASSETS_LICENSES.es.md](ASSETS_LICENSES.es.md) | [ASSETS_LICENSES.md](ASSETS_LICENSES.md) |

## Estructura del proyecto

```
apps/desktop   gnom3d        aplicación egui (editor, directo, patch, agentes, ventana de render, biblioteca)
apps/cli       gnom3d-cli    línea de comandos
crates/core                  escena, bus de comandos con deshacer, aparatos, DMX, fotometría, geometría, splats
crates/renderer              motor wgpu: raster, volumétricos, sombras, path tracer
crates/artnet                entrada Art-Net / sACN, merge, grabación, timecode, descubrimiento
crates/gdtf  crates/mvr      intercambio GDTF y MVR
crates/reports               dosier PDF, planos, rider, CSV
crates/mcp_server            gnom3d-mcp: herramientas, recursos, prompts, transacciones
crates/i18n                  textos en inglés y castellano
shaders/                     shaders WGSL
```

## Licencia

GNOM3D tiene doble licencia, [MIT](LICENSE-MIT) o [Apache 2.0](LICENSE-APACHE), a tu elección. La biblioteca de aparatos
incluida está convertida de la [Open Fixture Library](https://github.com/OpenLightingProject/open-fixture-library) (MIT);
ver [ASSETS_LICENSES.es.md](ASSETS_LICENSES.es.md) para todos los recursos de terceros.

<p align="center"><sub>Hecho por Santi Legaristi · parte de la familia DMX-GNOME</sub></p>
