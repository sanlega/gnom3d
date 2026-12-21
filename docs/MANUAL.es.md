[English](MANUAL.md)

# Manual de usuario de GNOM3D

Guía práctica de uso para diseñadores y técnicos de iluminación. Describe las funciones actuales de la aplicación de escritorio (`gnom3d`), la línea de órdenes (`gnom3d-cli`) y el servidor MCP (`gnom3d-mcp`).

## Índice

1. [Qué es GNOM3D](#1-qué-es-gnom3d)
2. [Instalación](#2-instalación)
3. [Primer show](#3-primer-show)
4. [Conectar la consola](#4-conectar-la-consola)
5. [Grabación y reproducción de sesiones DMX](#5-grabación-y-reproducción-de-sesiones-dmx)
6. [Óptica](#6-óptica)
7. [Focos reales (GDTF)](#7-focos-reales-gdtf)
8. [Intercambio (MVR)](#8-intercambio-mvr)
9. [Informes](#9-informes)
10. [Agentes de IA (MCP)](#10-agentes-de-ia-mcp)
11. [Atajos de teclado](#11-atajos-de-teclado)
12. [Formatos de archivo](#12-formatos-de-archivo)
13. [Solución de problemas](#13-solución-de-problemas)
14. [Limitaciones conocidas](#14-limitaciones-conocidas)

---

## 1. Qué es GNOM3D

GNOM3D es un visualizador 3D y herramienta de diseño de espectáculos escrito en Rust. Permite montar el recinto, colgar luminarias, hacer el patch DMX y ver en tiempo real lo que emite una consola externa por Art-Net o sACN. Funciona por completo en local; la conexión con agentes de IA mediante MCP es opcional.

GNOM3D **no es una consola ni un controlador**. No tiene listas de cues ni línea de tiempo de espectáculo: la programación del show se hace en tu consola externa, y GNOM3D dibuja el resultado. El ajuste manual de intensidad, color, pan, tilt, zoom y óptica en el inspector sirve para revisar posiciones, probar el rig y preparar vistas o informes.

### Modo simulación y seguridad

- La aplicación de escritorio muestra la insignia **SIMULACIÓN** en la barra superior y arranca con el mensaje «Modo simulación: no se envía DMX a equipos físicos.» en la barra de estado.
- **Ningún componente de `gnom3d` ni de `gnom3d-mcp` transmite DMX a la red.** Los receptores de Art-Net y sACN solo escuchan.
- El único programa que envía paquetes DMX es el emisor de pruebas `gnom3d-cli artnet-test`, que apunta a `127.0.0.1` (loopback local) por defecto.
- El visor principal está siempre en **modo trabajo**: iluminación de estudio fija, haces dibujados como conos simples y lentes con su color, sin sombras, haze ni bloom. Se ve todo desde cualquier ángulo y apenas gasta GPU.
- **Render realista** (botón de la barra, menú Ver o tecla **R**) abre una ventana aparte con la simulación completa (luz fotométrica, sombras, haze y bloom). Arriba se elige el modo (Realista, Fotorrealista, Lux, Arcilla, Haces, Alambre), la calidad y **Guardar imagen…** (PNG de lo que se ve). El panel de la derecha es la cámara:
  - **Fotorrealista** (aparece arriba del panel en ese modo): la escena se congela al empezar (el show en marcha o un vídeo no reinician el cálculo) y se refina hasta 64, 256 o 1024 muestras, con barra de progreso. **Quitar ruido** limpia la imagen desde las primeras muestras sin cruzar bordes ni manchar lentes. «Capturar el show ahora» toma de nuevo el estado actual y empieza otra vez; editar el documento también. Mover la cámara no tira lo calculado: cada píxel reutiliza su historia desde el fotograma anterior, así que la imagen sigue limpia mientras giras y vuelve a refinarse al parar. Con una GPU con trazado de rayos (Vulkan) usa RT por hardware (la barra de arriba lo indica, «RT por hardware» o «RT por software»); `GNOM3D_SOFTWARE_RT=1` fuerza el camino por software.
  - **Vista**: «Igual que el visor» (mismo encuadre y objetivo que el visor), «Cámara libre» o una cámara del show. **Objetivo** en mm (equivalente full frame, 29 mm ≈ el visor) para la cámara libre. Sobre la imagen, arrastrar gira, con la rueda pulsada o **Mayús** + arrastrar desplaza y la rueda acerca; mover la imagen pasa a la cámara libre desde ese mismo punto y objetivo. «Traer vista del visor» la coloca donde está la del visor.
  - **Exposición**: manual en pasos (EV) o **Auto**, que mide como una cámara (ponderada al centro, ignora el cielo negro y las lentes, ±6 EV) y se adapta en ~0,5 s; en Auto el deslizador es la compensación. **Luz de sala**: la luz del recinto sin el show, en lux (0 = negro, 3 = noche de festival, 50+ = pabellón iluminado).
  - **Color**: estilos de cámara (Natural, Cine, Foto concierto, Televisión), **balance de blancos** en kelvin (a 3200 K el tungsteno se ve blanco y los LED fríos azules), contraste (sobre la imagen final: separa sombras y luces, el blanco sigue blanco), saturación y la curva de **altas luces** (Neutra = color fiel de los LED; Fílmica = las luces fuertes van a blanco sin virar; Contraste = ACES). Doble clic en un deslizador lo devuelve a su valor por defecto.
  - **Lente**: halo (bloom) y viñeta.
  - **Rendimiento**: resolución interna (50/75/100 %), límite de fps (15/30/60) y **Luz de trabajo** propia de la ventana (foco cenital blanco que no es DMX ni brilla en el haze; apagada por defecto). Con la escena y la cámara quietas la ventana deja de dibujar; minimizada no dibuja.

### Convenciones

- **Unidades:** metros y grados en los archivos de proyecto. En el menú **Ver** → **Unidades** puedes mostrar y editar distancias en `m`, `cm`, `mm`, `ft` o `in`.
- **Ejes:** `+X` hacia la derecha del escenario (mirando desde el público), `+Y` hacia arriba, `+Z` hacia el público.
- **Universos DMX:** se numeran desde `1` (`1..63999`, convención sACN). En Art-Net, el universo `0` corresponde al universo `1` de GNOM3D (`universo Art-Net + 1 = universo GNOM3D`).

### Idioma

- La interfaz sigue el idioma del sistema: español si el sistema está en español, inglés en cualquier otro caso.
- Para cambiarlo, usa **Ver › Idioma** (en inglés aparece como **View › Language**). Las opciones son **Sistema**, **English** y **Español**. El cambio se aplica al momento.
- La elección se guarda junto al logo de los informes (`%APPDATA%\GNOM3D\language`; en Linux/macOS `~/.config/GNOM3D/language`) y se mantiene en los siguientes arranques.
- La variable de entorno `GNOM3D_LANG=es` o `GNOM3D_LANG=en` fuerza el idioma por encima de lo anterior.
- `gnom3d-cli` y `gnom3d-mcp` siguen el mismo idioma, y los informes (PDF y CSV) salen en el idioma activo. El CSV en español usa `;` como separador (lo que espera Excel en español); en inglés usa `,`.

---

## 2. Instalación

### Binarios precompilados

Las versiones etiquetadas (`v*`) se publican en [GitHub Releases](https://github.com/sanlega/gnom3d/releases):

- **Windows (`x86_64`):** instalador `GNOM3D-<versión>-windows-x64-setup.exe`, o el archivo `gnom3d-<tag>-windows-x86_64.zip`
- **macOS (Apple Silicon):** imagen de disco `GNOM3D-<versión>-macos-arm64.dmg`, o el archivo `gnom3d-<tag>-macos-aarch64.tar.gz`
- **Linux (`x86_64`):** `gnom3d-<tag>-linux-x86_64.tar.gz`

**Instalador de Windows.** Ejecútalo y sigue el asistente (en castellano o inglés). Instala para el
usuario actual, o para todos si lo eliges, añade GNOM3D al menú Inicio y, si los marcas, un acceso
directo en el escritorio y la asociación de archivos `.g3d`, para abrir un show con doble clic. Se
desinstala desde *Configuración › Aplicaciones*. El instalador aún no está firmado: si SmartScreen
muestra «Windows protegió su PC», elige *Más información › Ejecutar de todas formas*.

**Imagen de disco de macOS.** Abre el `.dmg` y arrastra GNOM3D a Aplicaciones. La app aún no está
notarizada, así que la primera vez macOS no la abre: ve a *Ajustes del Sistema › Privacidad y
seguridad* y pulsa *Abrir igualmente* junto al aviso de GNOM3D. Después macOS pide una vez permiso
para la red local (entrada Art-Net y sACN) y, si usas timecode LTC, el micrófono. Abierta desde el
Dock o Finder, la carpeta raíz del servidor MCP es `Documentos/GNOM3D`.

Cada archivo contiene los tres ejecutables (`gnom3d`, `gnom3d-cli` y `gnom3d-mcp`), `README.md`, `ASSETS_LICENSES.md` y los ficheros de licencia (`LICENSE*`).

Cada release adjunta `SHA256SUMS.txt` para comprobar la integridad de la descarga:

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

Descomprime el archivo en la carpeta que prefieras y ejecuta `gnom3d` (o `gnom3d.exe` en Windows).

### Compilar desde el código fuente

Necesitas una toolchain de Rust `1.90` o superior y una GPU compatible con `wgpu` (en Linux, además de las cabeceras X11/Wayland, instala `libasound2-dev` y `pkg-config` para el soporte de timecode MIDI/LTC).

```sh
cargo build --release --workspace
```

Los ejecutables quedan en `target/release/`. También puedes arrancarlos directamente con Cargo:

```sh
cargo run --release -p gnom3d                           # abre la app con la plantilla de concierto
cargo run --release -p gnom3d -- show.g3d               # abre un proyecto concreto
cargo run --release -p gnom3d-cli -- info show.g3d      # herramienta de línea de órdenes
cargo run --release -p gnom3d-mcp -- --root .           # servidor MCP por stdio
```

---

## 3. Primer show

Al abrir `gnom3d` sin argumentos se carga una plantilla de concierto con 24 cabezas móviles. La barra superior organiza el trabajo en cuatro espacios:

- **Diseño** (`1`): montar recinto, estructuras y focos; a la derecha aparece el inspector del objeto seleccionado (o la atmósfera si no hay nada seleccionado).
- **En vivo** (`2`): recepción Art-Net/sACN, mezcla, estado de universos, grabación y atmósfera. Al entrar en **En vivo**, la **Luz de trabajo** se apaga automáticamente; al volver a otro espacio se enciende de nuevo.
- **Patch** (`3`): tabla de direcciones DMX, auto-patch y monitor de canales en la parte inferior.
- **Agentes** (`4`): servidor MCP integrado y registro de actividad.

### Plantillas

Desde **Archivo** puedes empezar en blanco o partir de una escena ya montada y patcheada desde `1.001`:

- **Nuevo proyecto vacío**: escena sin objetos.
- **Nuevo desde plantilla de concierto**: escenario de 12 × 8 × 1,2 m, filas de truss a 7,5 m con 24 cabezas móviles, 6 LED PAR de contra y 2 PAR 64 frontales.
- **Nuevo desde plantilla de teatro**: escenario de 10 × 7 × 1 m, escaleras laterales, gradas de público, paredes, barra FOH y truss de wash (6 PAR 64 y 6 washes), ciclorama, patas y bambalina negras, telón de boca rojo recogido y atril.
- **Nuevo desde plantilla de club**: escenario de 6 × 4 × 0,6 m con cabina DJ en sala de 16 × 12 × 5 m, pórtico de ground support con 4 beams y 4 washes, 4 barras LED en el borde del escenario, cortina de hilo, PA con subgraves, monitor del DJ, columnas y barra.
- **Nuevo desde plantilla de pabellón**: escenario de 16 × 10 × 1,5 m en sala de 40 × 30 × 12 m, ground support frontal y trasero (torres con sleeve y motores), torres laterales con washes, truss FOH volado con motores (36 focos), fondo negro, riser de batería, line arrays volados, subgraves, monitores, valla antiavalancha y carpa FOH con mesa.
- **Nuevo desde plantilla de exterior**: escenario de 18 × 12 × 1,8 m, tres pórticos de ground support de 12 m, torres laterales, 8 uplights (54 focos), haze más ligero (`0,012 /m`), torres de PA con line arrays, subgraves, valla, rampa de carga, riser de batería y carpa FOH.

Desde la CLI puedes generar cualquiera de estas plantillas en un fichero `.g3d`:

```sh
gnom3d-cli new show.g3d --template theatre --name "Gira teatro"
gnom3d-cli new show.g3d --template concert --fixtures 48
```

Los valores admitidos para `--template` son `empty`, `concert`, `theatre`, `club`, `arena` y `outdoor`.

### La ventana Biblioteca

Pulsa `L`, el botón **Añadir desde la biblioteca** en el panel izquierdo o **Ver** → **Biblioteca**.

- Arriba tienes el campo **Buscar focos, estructuras, modelos…**, los filtros **Todo**, **Cabezas móviles**, **PAR y barras**, **Estructuras** y **Modelos**, y los botones **Importar GDTF…** e **Importar GLB…**, además de **Importar captura…** para recintos reales.
- A la izquierda aparecen las tarjetas con miniatura 3D. Al elegir una tarjeta, la columna derecha muestra una vista previa 3D giratoria (arrastra para girar, rueda para zoom, doble clic para reiniciar) y su ficha técnica (**Fabricante**, **Tipo**, **Potencia**, **Flujo**, **Haz**, **Pan / tilt**, **Velocidad**, **Color**, **Peso**, **Modos DMX** y **Datos**).
- La biblioteca integrada incluye nueve tipos genéricos con valores marcados como **Estimados** (no corresponden a un modelo real de fabricante):
  - `LED Moving Spot (400 W class)`
  - `Discharge Moving Beam (300 W class)`
  - `LED Moving Wash (19x15 W class)`
  - `PAR 64 (1000 W tungsten, CP62)`
  - `LED PAR RGBW (7x10 W class)`
  - `LED Batten RGB 1 m (12 cells)` (modo de 1 celda o 12 celdas RGB individuales)
  - `LED Pixel Bar RGBW 1 m (8 cells)` (8 celdas RGBW direccionables individualmente)
  - `CMY Moving Spot (600 W class)` (mezcla sustractiva CMY + CTO)
  - `Discharge Moving Spot, Colour Wheel (250 W class)` (rueda de color de 8 ranuras)

Además trae **focos reales**: 479 tipos de 98 marcas tomados de Open Fixture Library, con sus modos DMX, ruedas de color, gobos, prismas y píxeles. Usa el desplegable **Todas las marcas** para ver solo los de una marca. Si a un foco le falta un dato (flujo, ángulo, velocidades), se estima y se indica en su ficha. No incluye láseres, máquinas de humo ni pirotecnia. Las marcas que no están (por ejemplo V-Show) se pueden añadir con **Importar GDTF…**.

Cada foco se dibuja con el modelo de su familia (spot, beam, wash LED, barra móvil, PAR LED, PAR64, barra LED, panel, cegadora, estrobo o recorte) estirado a sus medidas. Sus LEDs se dibujan en la cara frontal en anillos, rejilla o línea según el foco, y cada celda toma el color de su píxel cuando llega DMX. Los canales **Ámbar**, **Lima** y **UV** tiñen el haz de forma aproximada.

Las estructuras (escenario, truss, bloques, escaleras, pantalla LED, público, haze…) se añaden desde la **Biblioteca** (filtro **Estructuras**). Para crear una cámara fija con el encuadre actual usa **Ver** → **Guardar cámara desde esta vista**; para importar un modelo, **Archivo** → **Importar modelo GLB…**.

Además hay piezas genéricas de rigging, escenografía y sonido (medidas representativas, sin marca ni peso; son solo visuales y no calculan cargas). Todas se editan en el inspector:

- **Truss triangular**, **Truss plano**, **Barra / tubo** y **Truss circular**: el truss tiene **Perfil** y **Radio de curva**. Con radio 0 es recto; con radio se curva alrededor de su origen (el centro del círculo) y con longitud 2π·radio cierra el círculo. El radio mínimo es 0,5 m.
- **Torre ground support** (altura y altura del **Sleeve block**, 0 = sin sleeve), **Motor de cadena** (el origen es el gancho; la cadena sube) y **Trípode** con barra en T.
- **Tarima** y **Riser de batería**: módulos de 2 × 1 m a la altura que quieras, con **Faldón** y **Ruedas**. **Rampa** (sube hacia su -Z local, como las escaleras), **Barandilla**, **Valla antiavalancha** (tramos de 1 m; el público queda en su +Z), **Atril**, **Mesa** y **Carpa FOH**.
- **Telón negro**, **Ciclorama**, **Cortina de hilo** y **Gasa**: un telón cuelga desde su origen hacia arriba, mirando a +Z, con tipo y color editables. La gasa se dibuja como una malla abierta (el visualizador no tiene transparencias).
- **Line array** (número de cajas y apertura por caja; el origen es el bumper), **Subgrave**, **Monitor de suelo** y **Altavoz**.
- **Columna** del recinto.

En los informes aparecen en las familias **Rigging**, **Escenografía** y **Sonido** (barandillas y vallas sumadas en metros), en los planos de planta y alzado, y en MVR como `<SceneObject>` con su caja.

### Añadir y colgar focos

- **En el suelo / punto de órbita:** haz doble clic en una tarjeta o pulsa **Añadir a la escena**.
- **Colgar en un truss:** selecciona un truss en la escena (antes o con la biblioteca abierta). El botón principal de la biblioteca cambia a **Colgar en \<nombre del truss\>**. Al pulsarlo, el foco se añade como hijo de ese truss, invertido (`180°` en X), 18 cm por debajo, en el primer hueco libre de 60 cm (un hueco se considera ocupado si ya hay otro foco a menos de 30 cm). Si el truss se llena, el foco se coloca en el suelo y aparece un aviso en la barra de estado. Para volver a colocar en el suelo sin deseleccionar el truss, pulsa **Mejor en el suelo**.
- **Jerarquías («Colgar de»):** puedes colgar o soltar cualquier objeto desde el selector **Colgar de** en la sección **Objeto** del inspector (mantiene su posición mundial y convierte sus coordenadas a locales respecto al padre). En la lista **Escena**, los hijos aparecen sangrados bajo su padre y se pueden plegar. Al mover o girar un truss con el ratón o el gizmo, todos los focos colgados de él se mueven juntos; si borras un padre, sus hijos pasan a quedar libres en su posición mundial y `Ctrl+Z` restaura el vínculo. Las plantillas ya cuelgan sus focos en los trusses y torres correspondientes.
- **Unir trusses:** al arrastrar un truss con el ratón cerca del extremo de otro (a menos de 40 cm), los extremos se acoplan automáticamente. Para esquinas, T y cruces añade una **Esquina de truss** (bloque de unión de ~290 mm) desde la biblioteca: un extremo de truss arrastrado cerca de cualquiera de sus seis caras se engancha a ella, y la esquina arrastrada se engancha a los extremos de truss.
- **Organizar varios objetos:** selecciona varios objetos (`Ctrl+clic` o arrastrando un rectángulo en vacío) y abre la sección **Organizar** del inspector para **Alinear** (respecto al último objeto clicado, requiere 2+), **Repartir** a distancias iguales (requiere 3+) o **Crear matriz** lineal o **Circular**.
- **Edición en grupo de focos:** si seleccionas varios focos y modificas un control en **Luz** u **Óptica**, solo se aplica el parámetro que tocas a todos los focos seleccionados, manteniendo sus demás valores.

### Un recinto real (gaussian splat)

Una captura 3D del sitio (Scaniverse, Polycam, Luma, Postshot…) exportada como `.ply`, `.splat` o `.spz` sirve de escenario.

1. **Archivo** → **Importar captura del recinto…**. Tarda unos segundos: la nivela (por sus paredes si las hay, así una cuesta real sigue en cuesta) y crea la malla que da sombras y corta los haces. La vista entra en la sala.
2. **Ajusta la medida:** en el inspector, **Marcar dos puntos**, haz clic en dos puntos cuya distancia conozcas (cuanto más separados, más preciso), escribe la **Distancia real** y pulsa **Ajustar escala**.
3. Si la sala quedó tumbada, usa **Girar en X** o **Girar en Z**: gira 90° y vuelve a nivelar.
4. Para moverla o girarla sobre el suelo, quita **Bloqueado**. Vuelve a ponerlo para no arrastrarla sin querer.
5. **Luz del recinto:** 0 deja solo la luz del show. Súbela para ver la sala con las luces encendidas.
6. **Recortes:** borra trastos, gente o ruido dentro de una caja, o conserva solo lo que hay dentro. Si la sala tiene techo, borrarlo permite verla en **Planta**; ten en cuenta que entonces tampoco da sombra.

**Ver en vez de la captura** muestra la malla aproximada. También la usan los modos de lux, arcilla y el trazado de rayos. En CLI: `gnom3d-cli import-splat show.g3d sala.ply --scale 1.0`.

Límites: la captura conserva las sombras y brillos del día en que se hizo, no tiene reflejos según el ángulo y la malla redondea detalles de unos pocos centímetros.

### Apoyar en el suelo

Selecciona objetos y pulsa `G` (o clic derecho → **Apoyar en el suelo**). Funciona sobre capturas, escenarios, tarimas, rampas y escaleras.

- **Tarimas, torres, mesas y carpas** quedan niveladas en el punto más alto que pisan, y cada pata baja hasta su suelo. El inspector muestra **Patas de X a Y m**.
- **Subgraves, cuñas, máquinas de humo, vallas y barandillas** se inclinan con la cuesta (hasta 25°).
- **Público:** cada persona pisa su propio suelo.
- **Apoyar juntos, a la misma altura:** para un montaje entero. Todo sube lo mismo, trusses y focos incluidos, y solo cambian las patas.

Un objeto apoyado (**Suelo** → **Apoyado** en el inspector) se vuelve a apoyar solo al moverlo. Si lo subes o bajas a mano, queda libre. En CLI: `gnom3d-cli rest show.g3d --only Tarima --together`.

Si la captura tiene un hueco, se usa el suelo de alrededor. Si tiene ruido por debajo y algo se hunde, quita ese ruido con un **Recorte**.

### Capas

Cada objeto puede tener una **capa** (por ejemplo «Iluminación», «Rigging» o «Público»). Escríbela en el campo **Capa** del inspector o elige una existente con el botón **▾** («Sin capa» la quita). En el explorador, la sección **Capas** lista cada capa con su número de objetos: pulsa el nombre para seleccionarlos todos, y usa **Ocultar/Mostrar** y **Bloquear/Desbloquear** para toda la capa de una vez (se deshace con `Ctrl+Z`). El buscador del explorador también encuentra objetos por su capa. Al importar un MVR cada objeto conserva su `<Layer>`, y los agentes pueden cambiarla con `scene_update_object` (campo `layer`).

### Patch DMX

Puedes patchear aparato a aparato o en bloque:

1. **Individual:** selecciona un foco y abre la sección **DMX** del inspector. Elige el **Modo** DMX, marca la casilla junto a **Dirección** y ajusta el universo (`U 1..63999`) y el canal (`@ 1..512`).
2. **En bloque:** cambia al espacio **Patch** (`3`). Elige el **Universo inicial** y pulsa **Patchear los que faltan** (asigna direcciones consecutivas sin partir un foco entre universos) o **Repatchear todo** (recalcula el patch completo desde ese universo).

Si dos focos se solapan o alguno supera el canal 512, aparece un aviso amarillo sobre la tabla (`FOCO`, `TIPO`, `DIRECCIÓN`, `CANALES`). A la derecha está el **MONITOR DMX** de los 512 canales (`000`–`255`) del universo elegido: muestra «lo que llega por la red» cuando hay señal DMX recibida, o «calculado del estado de los focos» si no ha llegado señal. Al hacer clic en un foco de la tabla, el monitor salta a su universo y resalta sus canales en naranja.

### Guardado y autoguardado

Guarda con **Archivo** → **Guardar** (`Ctrl+S`) o **Guardar como…**. Cada 60 segundos, si hay cambios sin guardar, GNOM3D guarda una copia automática en la carpeta temporal del sistema (`gnom3d-autosave.g3d`). Si la aplicación se cerró inesperadamente, al volver a abrirla aparece la ventana **¿Recuperar el trabajo sin guardar?** con las opciones **Recuperar** y **Descartar**.

---

## 4. Conectar la consola

GNOM3D escucha tráfico DMX de red desde el momento en que arranca.

### Puertos y protocolos

| Protocolo | Puerto UDP | Dirección de escucha | Numeración de universos | Notas |
| --- | --- | --- | --- | --- |
| Art-Net 4 (`ArtDmx`) | `6454` | `0.0.0.0:6454` | `0..32767` → en GNOM3D `1..32768` (`n + 1`) | Unicast o broadcast. Prioridad fija `100` al arbitrar frente a sACN. |
| sACN (ANSI E1.31) | `5568` | `0.0.0.0:5568` | `1..63999` → igual en GNOM3D (`n`) | Unicast a este equipo o multicast (`239.255.hi.lo`, suscripción automática a los universos patcheados en la interfaz por defecto). |

En sACN, GNOM3D solo procesa paquetes de datos de dimmer (start code `0x00`), ignora los paquetes marcados con el flag de *preview* y retira inmediatamente una fuente si envía `Stream_Terminated`.

### El panel «En vivo»

Pulsa `2` o la pestaña **En vivo**. El panel derecho agrupa los controles de recepción y monitoreo:

- **Entradas:** conmutadores para activar o detener la escucha de **Art-Net** (`UDP 6454`) y **sACN** (`UDP 5568`). Si un puerto no puede abrirse, se muestra el mensaje de error aquí y una insignia roja en la barra de estado.
- **Timecode:** selector de origen (**Art-Net**, **MIDI**, **LTC** o **Ninguno**), selector de puerto MIDI o entrada de audio cuando corresponda, valor actual y avisos si no hay dispositivo o permiso. Por defecto escucha solo **Art-Net**; los dispositivos MIDI o de audio únicamente se abren cuando los eliges.
- **Grabación:** controles para grabar y reproducir sesiones DMX (ver [sección 5](#5-grabación-y-reproducción-de-sesiones-dmx)).
- **Mezcla:** selector **HTP** / **LTP** y control del último look.
  - Si llegan varias fuentes al mismo universo, siempre mandan solo las fuentes activas con la **prioridad más alta** (Art-Net cuenta como `100`; sACN va de `0` a `200`).
  - Cuando varias fuentes activas comparten la prioridad más alta, sus valores se combinan canal a canal según el modo elegido: **HTP** (por defecto, gana el valor más alto) o **LTP** (gana la fuente que cambió ese canal por última vez).
  - Se admiten hasta **8 fuentes por universo**; las adicionales se ignoran. Una fuente que deja de emitir durante **2,5 s** sale de la mezcla.
  - **Retención del último look:** cuando todas las fuentes dejan de transmitir, GNOM3D mantiene el último estado recibido en pantalla (igual que un nodo DMX-GNOME) y muestra «Sin señal · mantiene el último look» en la barra de estado y «Sin señal: se mantiene el último look.» en la sección **Mezcla**.
  - **Soltar el último look:** borra todos los universos recibidos de memoria y devuelve el visor al estado guardado en el proyecto.
- **Universos:** tabla con las columnas `UNIV.`, `ORIGEN`, `PRIO.` y `ESTADO` para cada universo patcheado o con tráfico recibido.
  - `ORIGEN` muestra el protocolo y el nombre de fuente (en sACN) o IP (en Art-Net), o «N fuentes · HTP/LTP» si se están mezclando varias. Al pasar el ratón por encima se listan todas las fuentes con su IP:puerto, prioridad y paquetes recibidos.
  - `ESTADO` indica **en vivo**, **parado · mantiene** o **sin datos**. Si un universo recibe datos pero ningún foco está patcheado en él, aparece la nota «ningún foco».
- **Atmósfera:** controles de **Haze** (densidad en `/m`) y **Brillo frontal** (anisotropía `g` de Henyey-Greenstein).
- **Haze local:** el botón **Haze local** del panel izquierdo crea una caja de haze (8 × 5 × 8 m, `0,08 /m`) que se suma al haze general; con el haze general a 0 puedes tener haze solo en una zona. En el inspector ajustas **Ancho**, **Alto**, **Fondo** y **Densidad**. La densidad se difumina en el 30 % exterior de la caja. En el visor se ve su contorno (en color de acento si está seleccionada) y solo se ilumina donde la cruzan los haces. Se dibujan como mucho **8** a la vez.
- **Máquina de haze:** el botón **Máquina de haze** pone un hazer en el suelo que sopla hacia su `+Z` local. Su **Salida** (0–100 %) se ajusta en el inspector o, si le das una dirección DMX (un canal, `0–255`), llega desde la consola. Mientras funciona, delante de ella crece un penacho de haze y toda la sala se va llenando (a plena salida, alrededor del 60 % en un minuto); al pararla, el haze se va en unos minutos. Los ritmos son **estimados**, no medidos. El penacho cuenta dentro de los 8 volúmenes de haze. En los renders fijos (CLI y MCP) la máquina se muestra ya asentada en su salida. GNOM3D solo escucha ese canal: nunca acciona una máquina real.
- **Máquina de humo bajo (low fog):** el botón **Máquina de humo bajo** (o la casilla **Humo bajo** del inspector de una máquina) extiende una capa densa de unos 40–60 cm de alto hacia su `+Z` local, que no llena la sala. La capa se queda a la altura de la máquina: ponla en el suelo o en la tarima donde quieras el humo (no cae por el borde del escenario). Tiene el mismo canal DMX y los mismos ritmos estimados que el haze.
- **Viento:** en **Atmósfera › Viento** fija una corriente de aire en X y Z (m/s, hasta 20). Arrastra los penachos de haze y las capas de humo bajo en esa dirección, como si el aire los moviera mientras salen a unos 3 m/s (estimado). No afecta al haze general de la sala. Por MCP: `atmosphere_set` con `wind: [x, y, z]`.

En la barra de estado inferior aparecen las insignias verdes **ART-NET IN** y **SACN IN** cuando entra tráfico activo.

### Timecode

GNOM3D recibe timecode SMPTE (solo lectura, nunca emite) desde tres orígenes, elegibles en **En vivo** → **Timecode**:

- **Art-Net** (por defecto): lee paquetes **ArtTimeCode** (Art-Net 4) en el puerto UDP `6454`.
- **MIDI (MTC):** recibe mensajes *quarter-frame* (`0xF1`, reconstruidos con el desfase estándar de 2 fotogramas) y *full-frame* SysEx (`F0 7F … 01 01 hh mm ss ff F7`) desde el puerto MIDI de entrada que elijas.
- **LTC (audio):** decodifica SMPTE LTC (*biphase-mark*, trama de 80 bits con sincronismo `0x3FFD` y bandera *drop-frame*) desde cualquier canal (hasta 8) de la entrada de audio seleccionada.
- **Ninguno:** desactiva la recepción de timecode.

Por seguridad y rendimiento, GNOM3D no abre ningún puerto MIDI ni entrada de audio al arrancar: solo los abre cuando seleccionas un dispositivo concreto en **En vivo** → **Timecode**. Mientras llegan fotogramas (con un margen de 2 s desde el último), la barra de estado muestra `TC <origen> HH:MM:SS:FF` (`Art-Net`, `MIDI` o `LTC`) y al pasar el ratón indica la cadencia detectada (`24 fps`, `25 fps`, `29.97 DF` o `30 fps`). Es solo informativo: no dispara cues ni se guarda en grabaciones `.g3drec`.

### Probar sin consola (`gnom3d-cli artnet-test`)

Para comprobar el patch y la visualización sin conectar una mesa física, abre el proyecto en `gnom3d` y ejecuta desde otra terminal:

```sh
# Envía Art-Net (y ArtTimeCode a 25 fps) a 127.0.0.1:6454 durante 30 s
gnom3d-cli artnet-test show.g3d

# Envía sACN (prioridad 100, fuente "gnom3d-cli") a 127.0.0.1:5568
gnom3d-cli artnet-test show.g3d --sacn

# Cambiar destino o duración
gnom3d-cli artnet-test show.g3d --target 127.0.0.1:6454 --seconds 120
```

Anima pan, tilt y color con dimmer al 100 % y obturador abierto en todos los focos patcheados del archivo (incluidas celdas individuales en barras multipíxel y patrones animados en pantallas LED patcheadas), a unos 40 Hz. Pulsa `Ctrl+C` para detenerlo.

### Con un nodo DMX-GNOME

GNOM3D encuentra los nodos y lee su estado, pero nunca cambia su configuración: eso se hace desde la propia interfaz web del nodo.

- **Ver los nodos:** en **En vivo › Nodos**, pulsa **Buscar nodos**. Aparecen los nodos Art-Net que contestan (nombre e IP); los DMX-GNOME llevan la etiqueta `DMX-GNOME`. Un DMX-GNOME contesta como mucho cada 2 s; si deja de contestar más de 30 s, su nombre se atenúa.
- **Buscar DMX-GNOME por mDNS:** pulsa **Buscar DMX-GNOME por mDNS** para encontrar los nodos que anuncian el servicio `_dmxgnome._tcp` en la red local (3 s). Sirve aunque el nodo no conteste al ArtPoll (por ejemplo, si Art-Net no puede escuchar en este equipo). Muestra nombre, IP y versión de firmware, con los mismos botones **Leer estado** y **Abrir su web**. Solo envía consultas mDNS; en Windows, el cortafuegos puede pedir permiso la primera vez.
- **Leer estado:** muestra el modo del puerto (salida DMX, entrada DMX o píxeles), el universo, la mezcla, el número de fuentes y, en entrada DMX, a dónde envía el Art-Net (`port.inTarget`).
- **Abrir su web:** abre `http://<IP del nodo>/` en el navegador para configurarlo.

1. **Conectar a la web del nodo:**
   - En modo **hotspot** (configuración de fábrica: red WiFi `DMXgnome-XXXX`, contraseña `dmxgnome`), la interfaz web siempre está en `http://2.0.0.1` (subred `2.0.0.0/8`; tu ordenador recibirá una IP `2.x.x.x`).
   - Si el nodo ya está unido a la WiFi del local (modo **join**), accede por su IP en esa red o por mDNS (`http://<nombre>.local`, servicio `_dmxgnome._tcp`). Si no consigue unirse a la WiFi tras `wifi.joinTimeout` s, vuelve a abrir su propio hotspot (LED 2 en naranja).
2. **Pasar una consola DMX de cable hacia GNOM3D:**
   - En la web del nodo, pon el puerto en modo **entrada DMX** (`port.mode = dmx_in`). Este cambio reinicia el nodo unos 4 s (el LED 3 queda en cian cuando entra señal DMX por cable y en blanco si no hay señal).
   - Configura el destino de entrada (`port.inTarget`) como la **IP de tu ordenador** (recomendado por WiFi para enviar en unicast) o en `auto` (broadcast de la red actual).
   - Ajusta el universo Art-Net (`port.universe`, `0`–`32767`). Recuerda el desfase de Art-Net: `port.universe = 0` entra en GNOM3D como universo `1`.
3. **Mezclar la consola de cable con otra fuente de red (opcional):**
   - El nodo tiene un único transceptor DMX, por lo que no puede leer y sacar DMX por el mismo cable a la vez. Si quieres mezclar la mesa del cable con otra fuente de red antes de enviarla a GNOM3D, activa `port.mergeIn = true` en modo `dmx_in`, elige `port.merge` (`htp` o `ltp`) y configura el universo de red a mezclar (`port.mergeUniverse` en Art-Net —mismo net/subnet que `universe` y distinto de él— o `port.sacnUniverse` en sACN). El nodo enviará el resultado mezclado por Art-Net a `port.universe` hacia `port.inTarget` (hasta 50 fps).
4. **Usar el nodo en salida (`dmx_out`) en paralelo con GNOM3D:**
   - Si tu consola ya emite Art-Net o sACN por red, puedes mantener el nodo en `dmx_out` hacia los focos reales y enviar el mismo universo en paralelo a GNOM3D (por broadcast/multicast o añadiendo una segunda salida unicast hacia la IP del ordenador).

---

## 5. Grabación y reproducción de sesiones DMX

En **En vivo** (`2`), la sección **Grabación** permite capturar lo que llega de la consola para revisarlo después sin ella.

### Grabar

1. Con la consola emitiendo hacia GNOM3D, pulsa **Grabar**.
2. En la barra de estado aparece la insignia roja **REC m:ss.d** y en el panel el texto «Grabando m:ss.d · N cambios». Solo se registran los cambios de cada universo ya mezclado, así que los tramos estáticos apenas ocupan espacio (límite de 512 MiB).
3. Pulsa **Parar y guardar…** y elige un nombre de archivo `.g3drec` (por defecto `sesion.g3drec`). Si cancelas el diálogo, la grabación se descarta.

### Reproducir

1. Pulsa **Abrir grabación…** y selecciona un archivo `.g3drec`.
2. La reproducción arranca automáticamente y aparece la insignia ámbar **GRABACIÓN** en la barra de estado.
3. Usa **Pausa** / **Reproducir** y la barra de tiempo para desplazarte por la sesión. Si pulsas **Reproducir** al llegar al final, vuelve al principio.
4. Pulsa **Cerrar la grabación** para volver al modo normal.

**Importante:** mientras hay una grabación abierta, la escena sigue a la grabación y no a la red. Al cerrarla, GNOM3D vuelve a mostrar lo que llegue por Art-Net/sACN.

### Audio del show

En **En vivo › Audio del show**, pulsa **Cargar pista WAV…** (PCM de 16, 24 o 32 bits o float de 32 bits, mono o estéreo, de 8 a 192 kHz; hasta unos 80 min a 48 kHz). Suena por la salida de audio por defecto del sistema.

- **Sigue la grabación:** suena mientras se reproduce la grabación DMX abierta, desde el mismo punto. El audio marca el tiempo y la grabación lo sigue, así que no se desfasan aunque la ventana vaya lenta. Mover la barra de la grabación mueve también el audio.
- **Sigue el timecode:** suena mientras llega timecode del origen elegido en **Timecode** (Art-Net, MIDI o LTC) y se para si deja de llegar durante medio segundo. **Empieza en** indica en qué segundo de timecode empieza la pista (01:00:00:00 son 3600 s); **Aquí** toma el timecode que está llegando. Si la consola salta, el audio salta con ella (a partir de 150 ms de diferencia).
- **Probar sin consola:** carga una pista, elige **Sigue el timecode** con **Empieza en** = 0 y lanza `gnom3d-cli artnet-test show.g3d`, que envía timecode desde 00:00:00:00.

---

## 6. Óptica

GNOM3D simula los efectos ópticos tanto sobre las superficies iluminadas como dentro de los haces volumétricos en la niebla. En el inspector de un foco compatible:

- **Obturador** y **Estrobo** (sección **Luz**): casilla **Abierto** y deslizador **Estrobo** de `0` a `20 Hz` (`0` = luz fija; pulso con ciclo de trabajo del 25 %).
- **Iris (cierre)** (sección **Óptica**): de `0 %` (abierto) a `100 %` (cierre máximo, reduce el ángulo del haz hasta el 15 % del abierto). Estrecha el haz sin aumentar la intensidad en el centro.
- **Frost**: de `0 %` a `100 %`. Ensancha el haz hasta ×1,6 conservando los lúmenes totales (la intensidad central baja al repartirse la luz) y suaviza los bordes del haz y del gobo.
- **Gobo** y **Giro gobo**: cinco gobos procedurales (**Abierto**, **Puntos**, **Estrella**, **Breakup**, **Anillo**, **Barras**); en focos importados de GDTF con imágenes de gobo, la lista muestra **Gobo n (imagen)**. Rotación de `-60` a `+60 rpm` (`0` = quieto, negativo = antihorario).
- **Prisma** y **Giro prisma**: casilla **3 caras** y rotación de `0` a `30 rpm`.

El cálculo analítico de iluminancia (`lx`) tiene en cuenta intensidad, zoom, frost e iris; ignora estrobo, gobos y prisma.

### Modos DMX «Extended» de los tipos genéricos

Los tipos genéricos arrancan en modo `Standard`, que no incluye canales de óptica. Para controlar iris, frost, gobo o prisma desde la consola externa, selecciona un modo `Extended` en la sección **DMX** → **Modo** del inspector:

| Tipo genérico | Modo estándar | Modo extendido |
| --- | --- | --- |
| `LED Moving Spot (400 W class)` | `Standard 11ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, R, G, B, W, Zoom) | `Extended 16ch` (+ Iris, Frost, Gobo, GoboRotation, Prism) |
| `Discharge Moving Beam (300 W class)` | `Standard 9ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, R, G, B) | `Extended 12ch` (+ Gobo, GoboRotation, Prism) |
| `LED Moving Wash (19x15 W class)` | `Standard 11ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, R, G, B, W, Zoom) | `Extended 12ch` (+ Frost) |
| `PAR 64 (1000 W tungsten, CP62)` | `Dimmer 1ch` (Dimmer) | — |
| `LED PAR RGBW (7x10 W class)` | `Standard 6ch` (Dimmer, R, G, B, W, Shutter) | — |
| `LED Batten RGB 1 m (12 cells)` | `Standard 4ch` (Dimmer, R, G, B) | `Pixel 12xRGB 36ch` · `Pixel 12xRGB+Dim 37ch` |
| `LED Pixel Bar RGBW 1 m (8 cells)` | `Pixel 8xRGBW 32ch` (8 celdas R, G, B, W) | `Pixel 8xRGBW+Dim 33ch` · `Single-cell 5ch` |
| `CMY Moving Spot (600 W class)` | `Standard 11ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, C, M, Y, CTO, Zoom) | `Extended 16ch` (+ Iris, Frost, Gobo, GoboRotation, Prism) |
| `Discharge Moving Spot, Colour Wheel (250 W class)` | `Standard 8ch` (Pan 16b, Tilt 16b, Dimmer, Shutter, ColorWheel, Zoom) | `Extended 13ch` (+ Iris, Frost, Gobo, GoboRotation, Prism) |

### Convención de canales DMX de los tipos genéricos

Esta convención es propia de GNOM3D para sus tipos genéricos (`crates/core/src/dmx.rs`):

| Canal | Valores DMX (0–255) | Comportamiento |
| --- | --- | --- |
| Obturador / estrobo (`Shutter`) | `0–31` | Cerrado |
| | `32–63` | Abierto (luz fija) |
| | `64–223` | Estrobo de lento a rápido (`1` a `20 Hz`) |
| | `224–255` | Abierto (luz fija) |
| Iris (`Iris`) | `0` → `255` | `0` abierto → `255` cerrado al máximo |
| Frost (`Frost`) | `0` → `255` | `0` sin frost → `255` frost al máximo |
| Gobo (`Gobo`) | `0–9` | Abierto |
| | `10–19`, `20–29`, `30–39`, `40–49`, `50–255` | Franjas de 10: gobo 1 (Puntos), 2 (Estrella), 3 (Breakup), 4 (Anillo), 5 (Barras) |
| Rotación de gobo (`GoboRotation`) | `125–131` (`128 ± 3`) | Parado (`0 rpm`) |
| | `0–124` | Giro antihorario (hasta `-60 rpm` en `0`) |
| | `132–255` | Giro horario (hasta `+60 rpm` en `255`) |
| Prisma (`Prism`) | `0–63` | Fuera |
| | `64–127` | Dentro, parado |
| | `128–255` | Dentro y girando (`0` a `30 rpm`) |
| CMY (`Cyan`, `Magenta`, `Yellow`) | `0` → `255` | Mezcla sustractiva: `0` blanco (abierto) → `255` quita su componente complementario (`1 − v`) |
| CTO (`Cto`) | `0` → `255` | `0` blanco de lámpara → `255` tinte cálido (~3200 K) |
| Rueda de color genérica (`ColorWheel`) | Franjas de 32 (`0–31` … `224–255`) | Blanco, Rojo, Verde, Azul, Ámbar, Cian, Magenta, Amarillo (ranura discreta, sin colores partidos ni giro) |
| Celdas de píxel (`CellRed`/`Green`/`Blue`/`White`) | `0` → `255` por celda | Cada celda controla su segmento emisivo y su haz. En modos sin canal `Dimmer`, los propios canales RGB(W) de celda determinan el brillo. |

### Pantallas LED DMX

El objeto **Pantalla LED** (`led_screen`) representa un muro de vídeo alimentado por DMX:

- **Geometría y resolución:** ancho y alto en metros, y rejilla de píxeles acotada de `1×1` hasta `64×36` píxeles (configurable en el inspector o mediante MCP `venue_create_led_screen` / `scene_update_object`). La cara emisiva mira hacia el `+Z` local (hacia el público) sobre una carcasa oscura de 10 cm.
- **Disposición DMX:** 3 canales consecutivos (`R`, `G`, `B`) por píxel en orden de filas (de arriba abajo, de izquierda a derecha), empezando en el universo y canal indicados (`@ 1..510`). **Ningún píxel se parte entre universos:** el universo inicial lleva `(513 - dirección) / 3` píxeles y cada universo consecutivo siguiente lleva hasta `512 / 3 = 170` píxeles empezando en el canal `1` (los canales `511–512` quedan libres).
- **Rendimiento:** la textura RGBA8 sRGB se sube a la GPU únicamente en los fotogramas en los que cambia algún píxel.
- **Contenido (imagen o clip):** en el inspector, sección **Contenido**, pulsa **Imagen o clip (PNG)…** y elige uno o varios PNG. Uno es una imagen fija; varios son los fotogramas de un clip en orden alfabético, que se repite en bucle a la **Velocidad** indicada (fps, 25 por defecto). Se escalan a la rejilla de píxeles de la pantalla y se guardan dentro del `.g3d` (como máximo 24 MiB de fotogramas, unos 2 min a 25 fps en 64×36). El contenido se ve **hasta que llega DMX** a la pantalla: desde entonces manda el DMX, y al callar la red se queda su último aspecto. Con **Velocidad** 0 se queda en el primer fotograma. **Quitar** lo borra. Para sacar los fotogramas de un vídeo: `ffmpeg -i clip.mp4 -vf fps=25 f%05d.png`. Por MCP: `venue_set_screen_media`. Los renders fijos (CLI y MCP) muestran el primer fotograma.

### Público

El objeto **Público** (`audience`) llena un rectángulo centrado en su posición con gente de pie mirando hacia `-Z` (hacia el escenario si lo colocas delante). En el inspector ajustas **Ancho**, **Fondo** y **Separación** (0,4–5 m entre personas). Como máximo caben **2000 personas**: si un cambio lo supera, el valor vuelve atrás y aparece un aviso. Es solo visual: no sale en el rider, el plano ni el MVR.

---

## 7. Focos reales (GDTF)

GNOM3D lee archivos **GDTF 1.1 y 1.2** (`.gdtf`) para trabajar con direcciones y modos de aparatos reales.

### Cómo importar

- **Escritorio:** abre la **Biblioteca** (`L`) y pulsa **Importar GDTF…**. El tipo importado aparece filtrado en la biblioteca y queda listo para añadir o colgar.
- **CLI:**
  ```sh
  gnom3d-cli import-gdtf show.g3d foco.gdtf
  ```
- **MCP:** herramienta `fixture_type_import_gdtf`.

**Exportar un tipo a GDTF** (para otro visualizador o consola):

```bash
gnom3d-cli export-gdtf generic.spot foco.gdtf
gnom3d-cli export-gdtf gdtf.fabricante.modelo foco.gdtf --project show.g3d   # tipo importado en un show
```

Por MCP: `fixture_type_export_gdtf`. Se escriben los modos y canales (16 bits incluidos), las tablas de funciones de obturador, gobo y prisma, las ruedas de color y de gobos (sin imágenes) y los datos del haz (ángulo, flujo, potencia, peso). No se escriben modelos 3D, imágenes de gobo ni el haz medido IES/LDT.
- **MVR:** los `.gdtf` embebidos dentro de un archivo `.mvr` se importan automáticamente al importar el MVR.

Los tipos importados se guardan embebidos dentro del proyecto `.g3d` para que el show se abra igual en otro equipo, y la importación puede deshacerse con `Ctrl+Z`.

### Qué se simula y qué no

**Se simula:**

- Canales con mapeo lineal (en 8 o 16 bits cuando los dos primeros offsets son adyacentes): `Pan`, `Tilt`, `Dimmer`, color aditivo RGB/RGBW (`ColorAdd_R`/`ColorRGB_Red`, `ColorAdd_G`/`ColorRGB_Green`, `ColorAdd_B`/`ColorRGB_Blue`, `ColorAdd_W`), color sustractivo CMY (`ColorSub_C`, `ColorSub_M`, `ColorSub_Y`), `CTO`, `Zoom` y `Frost1`.
- Obturador, gobo y prisma por su tabla de funciones (`Shutter1`, `Gobo1`, `Prism1`): cada `ChannelFunction` y cada `ChannelSet` marca un rango DMX. Obturador: cerrado, abierto y estrobo (`Shutter1Strobe…`, con la frecuencia de `PhysicalFrom`/`PhysicalTo`; si el archivo deja el rango por defecto `0–1`, se estima de 1 a 20 Hz). Gobo: el número de ranura de la rueda (ranura 1 = abierto) y el giro de `Gobo1SelectSpin`. **Las imágenes de la rueda (`MediaFileName`, PNG en `wheels/`) se usan como gobos**: se pasan a 64 × 64 en escala de grises (negro o transparente tapa, blanco deja pasar), hasta 16 por tipo y 32 en toda la escena. La lista de imágenes para en la primera ranura sin imagen legible; a partir de ahí se dibujan los gobos genéricos de GNOM3D con ese número. Prisma: fuera (`NoFeature`, o rangos llamados «Open»/«Out»), dentro y girando (`Prism1Rotate`).
- Rueda de color discreta (`Color1`): lee las ranuras de `<Wheels>` (convirtiendo `Color` en CIE xyY a sRGB lineal) y sus rangos `DMXFrom` en `<ChannelSet>`; no simula colores partidos ni giro continuo.
- Si el aparato no tiene color RGB(W), CMY, CTO ni rueda de color válida, usa blanco fijo con la `ColorTemperature` del primer `<Beam>` (o `3200 K` por defecto).
- Datos físicos y de catálogo: fabricante, modelo, peso, potencia, flujo luminoso, ángulo de haz (y rango físico de pan, tilt y zoom leído de sus funciones), y los modos DMX (hasta 64 modos y 1024 canales por modo; `description.xml` hasta 16 MiB).

**No se simula todavía:**

- Iris (`Iris`), segunda rueda de gobos o de prismas (`Gobo2`, `Prism2`…), indexado y giro de gobo en canal aparte (`Gobo1PosRotate`), macros, canales `Shutter1`/`Gobo1`/`Prism1` con un único rango (sin tabla que leer), canales virtuales (`Offset="None"`), o canales `Color1` sin rueda/ranuras válidas.
- **Estos canales no desplazan el patch:** conservan su posición dentro del footprint del modo DMX para que las direcciones coincidan con la consola, y GNOM3D avisa de qué atributos no se simulan al importar (también figuran en las notas de la ficha del foco).
- No se importan las mallas 3D (`<Models>`) ni los espectros ni las imágenes de ruedas del GDTF: el cuerpo 3D y las velocidades de pan/tilt se toman del tipo genérico más parecido (spot, beam, wash, barra LED o PAR). Si el GDTF omite flujo, potencia, peso o ángulo de haz, se rellenan con estimaciones del tipo genérico y el aparato queda etiquetado como **Estimados**; si el GDTF aporta esos datos, queda como **Fabricante**.

### Haz medido (IES/LDT)

Sin datos medidos, el haz de cada foco sigue una curva genérica. Con el archivo fotométrico del fabricante (`.ies` IESNA LM-63, tipo C, `TILT=NONE`, o `.ldt` EULUMDAT), GNOM3D dibuja y calcula el haz real:

- **Escritorio:** selecciona los focos y pulsa **Aplicar fotometría IES/LDT…** en la sección «Foco» del inspector. La fila «Haz» pasa de «analítico» a «medido (IES/LDT)».
- **CLI:** `gnom3d-cli apply-ies show.g3d haz.ies [--type TYPE_ID]` (sin `--type`, a todos los focos).
- **MCP:** `fixture_apply_photometry` con `ids` y `path`.

Cada tipo de foco afectado se copia en un tipo derivado (`<tipo>+<archivo>`) con la forma del haz y los lúmenes medidos; ese tipo se guarda dentro del `.g3d`. Zoom, frost e iris escalan el haz medido igual que el genérico. Se puede deshacer.

---

## 8. Intercambio (MVR)

GNOM3D importa y exporta archivos **MVR 1.6** (`.mvr`) para intercambiar el plano y el patch con otras consolas y visualizadores.

### Cómo importar y exportar

- **Escritorio:** **Archivo** → **Importar MVR…** (añade los objetos al proyecto abierto en un solo paso de deshacer) y **Archivo** → **Exportar MVR…**.
- **CLI:**
  ```sh
  gnom3d-cli import-mvr show.g3d escena.mvr
  gnom3d-cli export-mvr show.g3d salida.mvr
  ```
- **MCP:** herramientas `scene_import_mvr` y `project_export_mvr`.

La conversión de coordenadas entre GNOM3D (metros, `+Y` arriba, `+Z` hacia el público) y MVR (milímetros, `+Z` arriba, `+Y` hacia el fondo) es automática.

### Qué incluye y cuáles son sus límites

- **Al exportar:** escribe `GeneralSceneDescription.xml` (MVR 1.6, una `<Layer>` por cada capa del proyecto; los objetos sin capa van a la primera) con `<Fixture>` (posición, rotación, `GDTFSpec`, `GDTFMode`, dirección DMX primaria `break="0"`, `FixtureID`), `<Truss>` y `<SceneObject>` (escenarios, bloques, escalones, modelos, pantallas y las piezas de rigging, escenografía y sonido; el truss curvo o de otro perfil sale como `<Truss>` con su caja).
  - Para focos genéricos de GNOM3D escribe `<type_id>.gdtf` en `GDTFSpec`, pero **no fabrica ni incrusta archivos `.gdtf` sintéticos** en el archivo `.mvr`.
  - No se exportan las cámaras de escena, el estado en vivo de los focos (dimmer/pan/tilt/color) ni la geometría 3D de estructuras y modelos.
- **Al importar:** lee capas, grupos (`<GroupObject>`) y jerarquías `<ChildList>` componiendo sus matrices; entiende direcciones DMX absolutas y en formato `universo.canal` (toma `break="0"` o la primera `<Address>`); e importa los `.gdtf` embebidos en el ZIP.
  - Si un foco apunta a un `GDTFSpec` que no viene embebido ni coincide con un tipo ya conocido en GNOM3D, se omite con un aviso. Si no encuentra el modo DMX indicado, usa el modo `0` con aviso.
  - **Medidas:** al exportar, cada truss, escenario, bloque, escalera y pantalla LED lleva una caja `.glb` con sus medidas reales (`<Geometry3D>`). Al importar, un `<Truss>` toma la longitud de su modelo `.glb` (y se centra en él, aunque el modelo empiece en un extremo) y un `<SceneObject>` entra como **bloque del tamaño de su modelo**. Un `.glb` de más de 32 MB se ignora sin cancelar la importación. Sin modelo `.glb` (o con `.3ds`), el truss entra con **4 m** y el objeto como **bloque de 1 × 1 × 1 m**. Un escenario vuelve como bloque, no como escenario. Una esquina de truss sale como `<Truss>` de 29 cm (MVR no tiene piezas de unión) y vuelve como truss de 29 cm.
  - No se importan `<FocusPoint>`, `<Support>`, `<VideoScreen>`, `<Projector>` (aunque sí se recorren los objetos hijos que cuelguen de ellos), `<Position>`, `<Class>`, `<UserData>`, mallas 3DS/glTF ni parches multi-break más allá del break principal.
  - Por seguridad, el importador rechaza enlaces simbólicos, rutas fuera del archivo, DTD XML y archivos que superen los límites (1024 entradas ZIP, `GeneralSceneDescription.xml` de 16 MiB, `.gdtf` embebido de 32 MiB y 128 MiB en total, 256 capas, 16 384 elementos o profundidad 64).

---

## 9. Informes

La herramienta de línea de órdenes genera documentación de producción directamente desde un `.g3d`:

```sh
gnom3d-cli report show.g3d salida_informes
```

En la app de escritorio: **Archivo › Exportar informes…** escribe los mismos cuatro archivos en la carpeta que elijas (pregunta antes de sobrescribir).

Desde un agente MCP: `report_get` devuelve el rider (Markdown), la hoja de patch, la planta (`plot_svg`), el alzado (`elevation_svg`) o las comprobaciones, y `report_export` los escribe dentro de la raíz: `.pdf` sin `view` es el dossier, con `view: "top"`/`"front"` la planta o el alzado; también `.svg`, `.md` y `.csv`. Los prompts `review_show` y `show_paperwork` guían a un agente para revisar el show y para escribir toda la documentación.

Crea la carpeta de salida si no existe y escribe cuatro archivos listos para imprimir o enviar:

- **`dossier.pdf`**: el documento completo. Cada tipo de luminaria tiene una **letra y un color** (A azul, B rojo, C verde…) que se repiten en el equipo, el patch y los planos. Páginas A4 con cabecera (tu logo o el nombre del show, y la sección) y pie («Página n de N»):
  - **Portada:** tu logo, nombre del show, fecha, cuatro cifras (luminarias y tipos, universos DMX, potencia en kW y amperios a 230 V, peso), estado de las comprobaciones e **índice** con número de página. Los datos de tipos genéricos se marcan como estimados (`*`).
  - **1 Equipo:** luminarias con su chip de color y letra, cantidad, fabricante, W por unidad, potencia y peso, con fila de totales y el reparto en trifásica; después escenografía, estructuras y otros equipos.
  - **2 Hoja de patch DMX:** una tabla por universo con una barra de canales usados de 512; cada fila lleva el color de su tipo, dirección `U.CCC`, nombre, modelo, modo, canales y posición (el truss del que cuelga). Conflictos en rojo y focos sin parchear al final; la cabecera se repite en cada página.
  - **3 Cargas en truss:** tabla por truss (ordenada por altura) con altura, longitud, luminarias, kg y kg/m, y total colgado.
  - **4 Comprobaciones:** cada línea con su gravedad (`ERROR`, `AVISO`, `INFO`): solapes DMX, focos que superan el canal 512, tipos desconocidos o modos inválidos, focos sin parchear, focos a más de `0,5 m` de cualquier estructura, universos en uso, pantallas LED y máquinas sin parchear, y potencia total estimada.
  - Al final, la planta y el alzado en A3 apaisado.
- **`planta.pdf`**: plano de planta en A3 apaisado a **escala normalizada** (1:20 a 1:2000, la mayor que cabe; se indica en el cajetín). Cuadrícula de 1 m, eje central (CL), trusses con su nombre y altura (una serie de 3 o más tramos numerados, como un halo, lleva una sola etiqueta), escenarios, pantallas, máquinas y cámaras, y cada luminaria con el símbolo de su tipo relleno de su color, su letra y su dirección DMX. Las direcciones que no caben sin solaparse se omiten y se avisa en la leyenda. A la derecha: leyenda con color, letra, modelo y cantidad, y cajetín (tu logo, show, vista, escala, fecha, luminarias).
- **`alzado.pdf`**: alzado frontal visto desde el público con la misma leyenda, línea de suelo, marcas de altura en el margen y la lista **ALTURAS** (qué está a cada cota).
**Tu logo en los informes.** En **Archivo › Logo de los informes…** elige un PNG, JPEG o SVG (máx. 4 MiB). Se guarda una vez para todos los shows (en `%APPDATA%\GNOM3D\logo`; en Linux/macOS `~/.config/GNOM3D/logo`) y sale en la portada, en la cabecera de cada página y en el cajetín de los planos. **Quitar logo de los informes** lo borra. Desde la CLI: `gnom3d-cli logo milogo.png` o `gnom3d-cli logo --remove`. Si la imagen está dañada se rechaza al elegirla.

- **`patch.csv`**: hoja de patch para Excel en español: UTF-8 con BOM, separador `;` (con la interfaz en inglés, `,` y columnas en inglés), columnas `Universo;Canal;Luminaria;Modelo;Modo;Canales;Posición;Conflicto`. Universo y canal van en columnas separadas para que Excel no lea `1.045` como 1045.

---

## 10. Agentes de IA (MCP)

GNOM3D incluye un servidor Model Context Protocol (`gnom3d-mcp`) que permite a clientes como Claude Code inspeccionar y modificar proyectos, calcular iluminancia y capturar vistas renderizadas. Ver también [MCP.es.md](../MCP.es.md).

### Cómo lanzarlo

1. **Integrado en la app de escritorio (HTTP, ves los cambios en directo):**
   - Abre el espacio **Agentes** (`4`) y pulsa **Iniciar servidor MCP en 127.0.0.1:7431**.
   - Cuando arranca aparece la insignia **SERVIDOR ACTIVO** (y **MCP** en la barra de estado), el bloque **Conectar Claude Code** con el botón **Copiar comando** y el registro **Actividad**.
   - También puedes arrancar la app con el servidor ya activo:
     ```sh
     gnom3d show.g3d --mcp-http 127.0.0.1:7431
     ```
   - Para conectar Claude Code a la app abierta:
     ```sh
     claude mcp add --transport http gnom3d http://127.0.0.1:7431/mcp
     ```
   - Las operaciones del agente comparten el mismo documento y el mismo historial de deshacer (`Ctrl+Z`) que la interfaz.
2. **Servidor independiente por stdio (headless):**
   ```sh
   gnom3d-mcp --root <carpeta> [--project show.g3d] [--read-only]
   ```
   Por ejemplo en Claude Code:
   ```sh
   claude mcp add gnom3d -- <ruta>/gnom3d-mcp --root <carpeta>
   ```
3. **Servidor independiente por Streamable HTTP (headless):**
   ```sh
   gnom3d-mcp --root <carpeta> --http 127.0.0.1:7431 [--token TOKEN] [--project show.g3d] [--read-only]
   ```
   El endpoint HTTP es `POST /mcp`.

### Seguridad

- **Carpeta raíz (`--root`):** toda lectura o escritura de ficheros se canonicaliza y debe quedar dentro de la carpeta raíz permitida (por defecto, el directorio actual; en la app de escritorio, la carpeta del `.g3d` abierto por argumento o el directorio de trabajo). Las rutas que salgan de la raíz se rechazan y cada herramienta exige la extensión adecuada (`.g3d`, `.png`, `.glb`, `.ply`, `.splat`, `.spz`, `.gdtf` o `.mvr`).
- **Modo solo lectura (`--read-only`):** en `gnom3d-mcp`, rechaza todas las herramientas que modifican la escena o escriben en disco.
- **Confirmación (`confirm: true`):** obligatoria para borrar objetos (`scene_delete_objects`), para descartar cambios sin guardar al crear o abrir un proyecto (`project_create`, `project_open`) y para sobrescribir un archivo al exportar MVR (`project_export_mvr`).
- **Red HTTP:** por defecto solo acepta direcciones loopback (`127.*`, `localhost:*`, `[::1]:*`); escuchar en otra dirección exige `--token` (`Authorization: Bearer <token>`). Valida la cabecera `Origin` permitiendo solo orígenes locales.
- **Sin salida física ni ejecución de órdenes:** no existe ninguna herramienta para ejecutar comandos del sistema ni para emitir DMX a equipos reales. El texto contenido en archivos importados se declara como dato, nunca como instrucción.

### Herramientas disponibles (47)

| Grupo | Herramientas (`tools.rs`) | Para qué sirven |
| --- | --- | --- |
| Proyecto | `project_create`, `project_open`, `project_save`, `project_get_info`, `project_validate` | Crear (con plantillas), abrir y guardar `.g3d`, consultar resumen y comprobar conflictos de patch. |
| Escena y edición | `scene_list_objects`, `scene_get_object`, `scene_create_object`, `scene_update_object`, `scene_set_parent`, `scene_delete_objects`, `scene_duplicate_object`, `scene_arrange`, `scene_array`, `scene_rest_on_ground`, `scene_batch_execute`, `scene_undo`, `scene_redo` | Listar, consultar, crear, editar, colgar/soltar jerarquía (`scene_set_parent`), borrar (`confirm:true`), duplicar, alinear/repartir, crear matrices lineales o circulares, apoyar en el suelo, ejecutar lotes atómicos y deshacer/rehacer. |
| Transacciones | `transaction_begin`, `transaction_diff`, `transaction_commit`, `transaction_rollback` | Agrupar varios pasos, inspeccionar qué cambió y confirmar o revertir todo el bloque. |
| Recinto | `venue_create_stage`, `venue_create_truss`, `venue_create_led_screen`, `venue_set_screen_media` | Crear un escenario rectangular, un truss recto genérico o una pantalla LED DMX, y ponerle una imagen o clip PNG. |
| Focos, luz y DMX | `fixture_search_library`, `fixture_get_specifications`, `fixture_add`, `fixture_set_attributes`, `fixture_set_patch`, `fixture_auto_patch`, `fixture_get_dmx_state`, `lighting_calculate_illuminance`, `atmosphere_set` | Buscar y consultar la biblioteca, añadir/colgar focos, ajustar luz y óptica, patchear, leer canales DMX, calcular lux en puntos y configurar haze. |
| Informes | `report_get`, `report_export` | Rider, hoja de patch, plano en planta y comprobaciones; exportarlos dentro de la raíz. |
| Importar y exportar | `fixture_type_import_gdtf`, `fixture_type_export_gdtf`, `fixture_apply_photometry`, `scene_import_mvr`, `project_export_mvr`, `scene_import_model`, `scene_import_splat`, `scene_calibrate_splat` | Importar focos `.gdtf`, importar/exportar escenas `.mvr`, importar modelos `.glb` y capturas de recintos (`.ply`, `.splat`, `.spz`) dentro de la raíz, y ajustar la escala de una captura. |
| Cámaras y render | `camera_create`, `render_capture_view` | Crear cámaras en escena y capturar vistas renderizadas en PNG (devueltas al cliente y opcionalmente guardadas). |

Además expone 6 recursos de solo lectura (`gnom3d://project/current`, `gnom3d://scene/objects`, `gnom3d://fixtures/library`, `gnom3d://dmx/universes`, `gnom3d://reports/validation`, `gnom3d://system/capabilities`) y los prompts guiados `design_stage` (montar un escenario), `review_show` (revisar patch, colgado, cargas y aspecto, y corregir en una transacción) y `show_paperwork` (escribir rider, patch, planta y alzado).

---

## 11. Atajos de teclado

En macOS, sustituye `Ctrl` por `Cmd`. Los atajos de una sola tecla solo se desactivan mientras escribes dentro de un campo de texto.

### Teclado

| Atajo | Acción |
| --- | --- |
| `Ctrl+O` | Abrir proyecto (`.g3d`) |
| `Ctrl+S` | Guardar proyecto |
| `Ctrl+Z` | Deshacer |
| `Ctrl+Y` o `Ctrl+Mayús+Z` | Rehacer |
| `Ctrl+A` | Seleccionar todos los objetos visibles y no bloqueados |
| `Ctrl+D` | Duplicar la selección (las copias de focos se crean sin patch) |
| `Supr` | Eliminar la selección |
| `F` | Encuadrar la selección en el visor |
| `1` / `2` / `3` / `4` | Cambiar a **Diseño**, **En vivo**, **Patch** o **Agentes** |
| `L` | Abrir o cerrar la ventana **Biblioteca** |
| `W` | Herramienta **Mover** |
| `E` | Herramienta **Rotar** |
| `M` | Herramienta **Medir** (clic en dos puntos) |
| `Esc` | Si la **Biblioteca** está abierta, la cierra; si no, deselecciona, borra la medida y sale de **Mirar por la cámara** |

### Ratón y modificadores en el visor

| Gesto | Acción |
| --- | --- |
| Clic izquierdo | Seleccionar un objeto (`Ctrl+clic` añade o quita de la selección) |
| Arrastrar clic izquierdo en vacío | Selección por rectángulo (`Ctrl` suma a la selección actual) |
| Arrastrar objeto o gizmo | Mover o rotar la selección (`Mayús` al arrastrar libremente: mover en altura `Y`; `Ctrl`: paso de `25 cm` al mover o `15°` al rotar) |
| Clic derecho | Menú contextual del objeto (en el visor o en la lista **Escena**) |
| Arrastrar botón derecho | Orbitar cámara (en vista **Perspectiva**) |
| Arrastrar botón central o `Mayús` + botón derecho | Desplazar cámara (pan) |
| Rueda del ratón | Zoom |

---

## 12. Formatos de archivo

### Proyecto `.g3d`

JSON legible y versionado (`format: "gnom3d-project"`, `version: 1`). Almacena el nombre del proyecto, todos los objetos de la escena, la atmósfera, los modelos `.glb` importados (embebidos y deduplicados por contenido) y los tipos de foco GDTF importados (`fixture_types`). De este modo el archivo es autocontenido y no depende de ficheros externos al moverlo de equipo, con una excepción: las capturas de recintos se guardan en la carpeta `splats` junto al `.g3d`. Cópiala con él.

Al guardar se usa escritura atómica: escribe primero `<archivo>.g3d.tmp`, copia la versión previa a `<archivo>.g3d.bak` si ya existía y sustituye el destino. Si intentas abrir un `.g3d` de una versión superior a la que soporta tu compilación, GNOM3D avisa y no lo sobrescribe.

### Grabación DMX `.g3drec`

Formato binario compacto: cabecera de 8 bytes `G3DREC1\n` seguida de registros de 518 bytes (`u32` milisegundos desde el inicio en little-endian, `u16` universo en little-endian y los 512 bytes de canales). Solo guarda un universo cuando cambia al menos un canal; **no almacena timecode**. Al abrir se valida la cabecera, la integridad de los registros, que el tiempo no retroceda y que el tamaño no supere 512 MiB.

### Resumen de extensiones

| Extensión | Uso | Dónde se usa |
| --- | --- | --- |
| `.g3d` | Proyecto de GNOM3D | Escritorio, CLI, MCP |
| `.g3d.bak` / `.g3d.tmp` | Copia de seguridad anterior y archivo temporal de guardado | Escritorio, CLI, MCP |
| `.g3drec` | Grabación de sesión DMX | Escritorio (**En vivo** → **Grabación**) |
| `.gdtf` | Ficha de luminaria GDTF 1.1/1.2 | Importación en escritorio, CLI, MCP y dentro de `.mvr` |
| `.mvr` | Intercambio de escena MVR 1.6 | Importar y exportar en escritorio, CLI, MCP |
| `.ply`, `.splat`, `.spz` | Captura gaussian splat de un recinto (máx. 12 M splats; el `.ply` comprimido de SuperSplat no se admite) | Importación en escritorio, CLI y MCP |
| `.g3dsplat` | Captura ya preparada, con su malla | La crea GNOM3D en `splats/` al guardar |
| `.glb` | Modelo 3D glTF binario (solo geometría triangular, máx. 2 M triángulos, sin texturas) | Importación en escritorio y MCP (se incrusta en el `.g3d`) |
| `.png` | Imagen renderizada (1920×1080 calidad alta desde el menú del escritorio) | Escritorio, CLI (`render`), MCP (`render_capture_view`) |
| `.pdf`, `.csv` | Dossier técnico (`dossier.pdf`), planta y alzado en A3 (`planta.pdf`, `alzado.pdf`) y hoja de patch (`patch.csv`) | CLI (`gnom3d-cli report`), escritorio, MCP |

---

## 13. Solución de problemas

### Puerto ocupado (`ART-NET: ERROR` o `SACN: ERROR`)

Si al arrancar aparece la insignia roja **ART-NET: ERROR** o **SACN: ERROR** en la barra de estado y el aviso «No se puede escuchar en UDP 6454/5568 (¿otra aplicación lo usa?)» en **En vivo** → **Entradas**, otro programa en el mismo equipo ya tiene reservado ese puerto (por ejemplo otra instancia de GNOM3D, un software de consola escuchando el mismo protocolo o un puente Art-Net).

- Cierra el programa que ocupa el puerto (o cambia su protocolo/configuración de red).
- En **En vivo** → **Entradas**, vuelve a activar el conmutador `UDP 6454` o `UDP 5568` (si estaba marcado en error, desactívalo y vuélvelo a activar para reintentar la apertura del puerto).
- Si usas una consola en el mismo equipo y ocupa Art-Net, prueba a enviar desde la consola por **sACN** (UDP `5568`) o viceversa.

### No llega señal DMX

1. **Descarta problemas de red con la prueba local:** con el proyecto abierto en `gnom3d`, ejecuta `gnom3d-cli artnet-test <tu_show.g3d>` (o añade `--sacn`). Si los focos se mueven, GNOM3D y tu patch funcionan bien y el problema está en la consola o en la red.
2. **Comprueba si hay una grabación abierta:** si aparece la insignia **GRABACIÓN** en la barra de estado, GNOM3D está reproduciendo un `.g3drec` e ignora la red. Pulsa **Cerrar la grabación** en **En vivo**.
3. **Revisa las entradas:** en **En vivo** → **Entradas**, verifica que el protocolo que usas está encendido.
4. **Revisa el número de universo:** en Art-Net, el universo `0` de la consola llega como universo `1` en GNOM3D. En la tabla **Universos** de **En vivo**, si ves tráfico `en vivo` pero junto a él aparece «ningún foco», el patch del show no coincide con el universo que está llegando.
5. **En sACN:**
   - Comprueba que la consola no esté emitiendo en modo *Preview* (GNOM3D ignora paquetes sACN marcados como preview).
   - Comprueba que los focos estén patcheados en el universo que envías (el receptor se une al multicast solo para los universos usados por el rig).
   - Si el equipo tiene varias tarjetas de red (por ejemplo Ethernet y WiFi a la vez), sACN multicast se une únicamente en la interfaz por defecto del sistema; prueba a enviar sACN en **unicast** a la IP del ordenador o usa Art-Net unicast.
6. **Luz congelada:** si aparece «Sin señal · mantiene el último look», la red dejó de transmitir y GNOM3D conserva el último frame recibido. Pulsa **Soltar el último look** en **En vivo** para volver al estado del proyecto.

### Cortafuegos en Windows

Si `gnom3d-cli artnet-test` funciona en el mismo ordenador pero los paquetes desde una consola externa o un nodo DMX-GNOME no llegan, es probable que **Windows Defender Firewall** esté bloqueando el tráfico UDP entrante hacia `gnom3d.exe`:

1. Comprueba el perfil de la red a la que estás conectado (Privada o Pública) en la configuración de red de Windows.
2. Abre **Seguridad de Windows** → **Firewall y protección de red** → **Permitir una aplicación a través de firewall** y asegúrate de que `gnom3d.exe` tiene permiso en el perfil de esa red (o crea reglas de entrada para **UDP 6454** y **UDP 5568**).
3. Comprueba que la IP y la máscara de subred del ordenador coinciden con las de la consola o el nodo (por ejemplo, `2.x.x.x` con máscara `255.0.0.0` al conectar al hotspot de DMX-GNOME en `2.0.0.1`).

---

## 14. Limitaciones conocidas

Estas capacidades aún no están disponibles o son parciales en esta versión:

- **Óptica y color:** colores partidos o giro continuo en ruedas de color, las máquinas de haze llenan la sala con ritmos estimados (sin viento ni corrientes de aire). En barras multipíxel con más de 16 celdas, los segmentos emisivos se dibujan todos pero las luces proyectadas se agrupan en 16 emisores.
- **Focos GDTF:** al exportar GDTF no se escriben las imágenes de gobo. No se ha comprobado con un foco real si la imagen del gobo se proyecta espejada (la especificación no deja clara la orientación).
- **Fotometría y render:** el haz medido IES/LDT usa el perfil axial medio (sin asimetrías horizontales); el sombreado de superficies es Lambert + Blinn-Phong sin IBL ni texturas en `.glb`; solo las primeras 48 luces en orden de escena proyectan sombras y ocluyen haces en la niebla; el cálculo de lux es directo sin oclusión; el culling de luces es por mosaicos de pantalla (sin clusters en profundidad).
- **Intercambio y 3D:** MVR solo lleva cajas con las medidas (no la forma real de cada objeto) y no lee modelos `.3ds`; en modelos 3D solo se importa `.glb` (sin OBJ, FBX ni STEP).
- **Editor:** la esquina de truss es un bloque genérico de unión (no un modelo concreto de esquina de 2, 3 o 4 vías).
- **Red y sincronía:** RDM, OSC y control MIDI (más allá de timecode MTC) están planificados; las grabaciones `.g3drec` no guardan timecode; sACN multicast solo se une en la interfaz de red por defecto y falta validarlo con consola física; los nodos DMX-GNOME se ven y se leen, pero se configuran desde su propia web.
- **Fuera de alcance por diseño:** cues y línea de tiempo de espectáculo (se programan en la consola externa).
