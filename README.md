<img src="assets/icon.svg" width="64" height="64" alt="">

# GNOM3D

Diseño, visualización y simulación de espectáculos en 3D, nativo en Rust. Parte del ecosistema
DMX-GNOME. Es un visualizador: el DMX llega de fuera (consola, DMX-GNOME) por Art-Net o sACN; GNOM3D
no es una consola. Funciona 100 % en local; la IA (vía MCP) es opcional.

> Estado: **fases 0–9 cerradas** (editor, iluminación, estándares, en vivo, informes, contenido, documentación y distribución). Ver [FEATURES.md](FEATURES.md) para saber qué está
> implementado y verificado, y [ROADMAP.md](ROADMAP.md) para lo que falta.

## Qué hace hoy

- Editor 3D nativo (`gnom3d`): escenarios, truss, escaleras, gradas, paredes, pantallas LED DMX,
  luminarias (incluidas barras multipíxel), modelos GLB y cámaras; selección múltiple y por
  rectángulo, gizmos mover/rotar, medición, alinear, distribuir, arrays lineales y circulares,
  ajuste manual de focos (también en grupo), edición numérica en m/cm/mm/ft/in, deshacer/rehacer,
  autoguardado con recuperación, vistas Persp/Top/Front/Side, perfiles gráficos.
- Motor GNOM3D Engine (wgpu): forward HDR, haces volumétricos (single scattering, Beer-Lambert,
  Henyey-Greenstein) por intersección analítica rayo-cono, tone mapping ACES.
- Fotometría: candelas derivadas del flujo (lm) conservando lúmenes al hacer zoom, ley del inverso
  del cuadrado, cálculo de lux. Datos de aparatos **estimados** y etiquetados como tal.
- Patch DMX: universos, auto-patch, detección de solapes, monitor DMX, mapeo DMX ↔ atributos
  (16 bit pan/tilt). Entrada Art-Net y sACN (E1.31, multicast y unicast, prioridades) activa al
  arrancar, espacio «En vivo» con el estado de cada universo y dispositivo virtual de prueba.
- Servidor MCP (`gnom3d-mcp`, stdio y HTTP) con 44 herramientas, recursos `gnom3d://`,
  transacciones y captura de imagen. Integrado también en la app de escritorio.
- Proyectos `.g3d` (JSON versionado, guardado atómico con `.bak`).

## Descargas

Los binarios precompilados se publican automáticamente en [GitHub Releases](https://github.com/sanlega/gnom3d/releases) con cada etiqueta `v*`:

- **Windows (`x86_64`)**: `gnom3d-<tag>-windows-x86_64.zip`
- **Linux (`x86_64`)**: `gnom3d-<tag>-linux-x86_64.tar.gz`
- **macOS (`aarch64`)**: `gnom3d-<tag>-macos-aarch64.tar.gz`

Cada paquete incluye los tres ejecutables (`gnom3d`, `gnom3d-cli` y `gnom3d-mcp`), `README.md`,
`ASSETS_LICENSES.md` y los ficheros `LICENSE*` presentes en el repositorio.

Comprobación de integridad con `SHA256SUMS.txt` (adjunto en cada release):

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

Para compilar desde el código fuente (o si todavía no hay release para tu plataforma), consulta la
sección siguiente.

## Inicio rápido

```sh
cargo run --release -p gnom3d                      # app de escritorio (abre una plantilla de concierto)
cargo run --release -p gnom3d -- show.g3d --mcp-http 127.0.0.1:7431
cargo run --release -p gnom3d-cli -- new show.g3d --fixtures 24
cargo run --release -p gnom3d-cli -- render show.g3d view.png --quality high
cargo run --release -p gnom3d-cli -- bench --fixtures 100,500,1000
cargo run --release -p gnom3d-cli -- artnet-test show.g3d     # envía Art-Net a 127.0.0.1 (--sacn: sACN)
cargo run --release -p gnom3d-mcp -- --root .                 # servidor MCP por stdio
```

Conectar Claude Code a la app abierta: `claude mcp add --transport http gnom3d http://127.0.0.1:7431/mcp`
(o por stdio: `claude mcp add gnom3d -- <ruta>/gnom3d-mcp --root <carpeta>`).

Documentación: [ARCHITECTURE.md](ARCHITECTURE.md) · [MCP.md](MCP.md) · [PERFORMANCE.md](PERFORMANCE.md) ·
[ASSETS_LICENSES.md](ASSETS_LICENSES.md) · [docs/adr](docs/adr) · [CHANGELOG.md](CHANGELOG.md)

Manual de usuario: [docs/MANUAL.md](docs/MANUAL.md)

## Seguridad

La aplicación arranca en simulación aislada: **ningún componente transmite DMX a equipos reales**.
Art-Net y sACN solo se reciben (escuchan en UDP 6454 y 5568 desde el arranque). El emisor de pruebas de la CLI apunta a loopback por defecto. El servidor
MCP restringe rutas a una carpeta raíz, exige `confirm:true` para borrar, y por HTTP solo escucha en
loopback salvo que se configure un token.
