[English](CHANGELOG.md)

# Changelog

## 1.1.0 — 2026-12-21 — inglés e instaladores

- Interfaz en inglés (ahora el idioma por defecto), con el español disponible. El idioma sigue al
  del sistema y se cambia en Ver › Idioma; informes y CLI también salen en los dos idiomas.
- Instaladores: un DMG de arrastrar a Aplicaciones para macOS (GNOM3D.app, con los textos de
  permiso para la entrada de audio LTC y la red local) y un asistente de instalación para Windows
  (menú Inicio, acceso directo en el escritorio y asociación de `.g3d` opcionales, desinstalador).
  Los archivos zip y tar.gz siguen disponibles.
- Icono nuevo; en Windows y Linux también lo llevan la ventana y `gnom3d.exe`.
- Abierta desde Finder, un lanzador de escritorio o un acceso del menú Inicio (que arrancan en `/`
  o en la carpeta de instalación), la raíz MCP es ahora `Documentos/GNOM3D` en vez de todo el
  disco o la carpeta del programa.
- Manual de usuario, README y documentación en inglés, cada uno con su versión en castellano; los
  shows de demostración usan nombres en inglés.

## 1.0.0 — 2026-12-21 — primera versión estable

Unifica en `master` todo el trabajo de las fases 0–9, el render realista y fotorrealista (tecla R),
las capturas gaussian splat de recintos y el apoyo sobre suelo irregular. Binarios para Windows,
Linux y macOS.

- Haze en vistas ortogonales (Planta, Alzado, Perfil): el cono de cada haz se resuelve desde el punto
  del rayo más cercano al foco; con la cámara a cientos de metros la precisión de 32 bits oscurecía
  el haze (−8 % a 500 m en Metal). Las vistas en perspectiva no cambian.
- Fotorrealista: al girar la cámara ya no quedan estelas de los haces. El haze tiene su propio
  historial, corto mientras la cámara se mueve (depende de la dirección de la vista, no de la
  superficie de detrás), y el historial de las superficies se reproyecta con interpolación bilineal.

- Corregido: la app mostraba las vistas 3D (principal, «Render realista» y biblioteca) más oscuras y
  saturadas que la imagen exportada, por decodificar el sRGB dos veces. Ahora coinciden; quien hubiera
  subido la exposición para compensarlo tendrá que bajarla.
- Apoyar en el suelo (tecla `G`, clic derecho, inspector, CLI `rest`, MCP `scene_rest_on_ground`):
  sobre una captura o una tarima, las estructuras quedan niveladas en el punto más alto y cada pata
  baja hasta su suelo; subgraves, cuñas y vallas se inclinan con la cuesta, y cada persona del público
  pisa donde le toca. «Apoyar juntos, a la misma altura» sube todo el montaje a una sola altura, con trusses y focos.
- Las capturas se nivelan por sus paredes a plomo cuando las hay: una plaza en cuesta sigue en cuesta.
- El público son personas con ropa y posturas distintas, no bloques.
- Recintos reales como gaussian splats (`.ply`, `.splat`, `.spz`): al importar se nivela el suelo y se
  crea la malla proxy que da sombras y corta los haces. Los focos y pantallas iluminan la captura;
  «Luz del recinto» fija cuánta luz de sala hay. Escala por dos puntos y su distancia real, giros
  de 90°, hasta 8 zonas de recorte y medición sobre la propia captura. Las capturas se guardan en
  `splats/` junto al proyecto. CLI `import-splat`, MCP `scene_import_splat` y `scene_calibrate_splat`.
  Con 308 luces a 1080p (RTX 4080 SUPER): 1,7 M splats, 6,7 ms de GPU; 6,9 M, 19,7 ms.
- Fotorrealista profesional: trazado de rayos por hardware (ray query de wgpu sobre Vulkan, BLAS por
  malla cacheada y TLAS por cambio de geometría; `GNOM3D_SOFTWARE_RT=1` vuelve al BVH por software).
  Muestreo de luces por RIS sobre todos los focos y de haces por RIS con dos sombras: de 7 a ~65
  muestras/s a 1080p y ~100 a 1087×785 en la ventana (256 muestras en unos 2,5 s). Mover la cámara
  reproyecta la historia de cada píxel en vez de reiniciar, y el filtro de ruido pasa a ser un
  à-trous de 5 pasadas guiado por varianza (normal, profundidad y tipo de superficie): limpio desde
  ~4 muestras sin oscurecer la imagen.
- Filtro de ruido por color (no solo brillo: un haz rojo ya no sangra en uno verde igual de
  brillante), con la varianza y la referencia tomadas solo de la misma superficie; pantallas LED
  filtradas en su propio plano y lentes intactas. Al girar, el cielo guarda poca historia (sin estelas
  de haces). Salir del fotorrealista libera sus buffers y estructuras de la GPU; el modo HW ya no
  construye BVH en CPU ni guarda copias de vértices, y reutiliza los bind groups.
  `GNOM3D_SOFTWARE_RT=1` tampoco pide ray queries al abrir el dispositivo. Una sombra diferida de un
  foco que acaba de moverse o hacer zoom obliga a dibujar otro fotograma hasta quedar al día.
- Correcciones de la revisión: sombras diferidas y jitter de TAA por fotograma dibujado (ya no se
  quedan viejas tras editar), la EV manual no afecta a Auto, rugosidad de tarimas igual en ambos
  pases, «Quitar ruido» repinta al cambiarlo y la resolución interna ya no se aplica dos veces.

- Ventana de render, segunda pasada: la cámara libre hereda objetivo y encuadre al tocarla (también
  desde planta/alzado), «Igual que el visor» usa el objetivo del visor, el paneo sigue al objetivo y
  arrastrar con cualquier botón gira (rueda o Mayús desplaza). Cambiar un ajuste se ve al momento
  (antes esperaba a otro evento), no dibuja antes de conocer su tamaño, libera la GPU al cerrarse
  por cualquier vía y «Capturar el show ahora» reinicia aunque haya terminado. Compensación de la
  autoexposición separada de los estilos (`RenderOptions::ae_compensation_ev`), luz de sala en lux,
  luz de trabajo propia y deslizadores con doble clic para restablecer.
- Contraste aplicado sobre la imagen ya mapeada (curva en pasos alrededor del gris medio que mantiene
  el blanco): antes multiplicaba la luz antes de la curva y quemaba los haces o agrisaba AgX.
- Filtro de ruido del fotorrealista: no mezcla lentes ni pantallas con superficies, mezcla en el
  dominio visible (una luciérnaga no ilumina su vecindad), se retira de forma continua y la muestra
  guía va al centro del píxel; la varianza ya no puede desbordar.
- Realismo: todas las luces proyectan sombra (cinco niveles de mapa; los pequeños se redibujan por
  turnos y con un solo muestreo), así las paredes ya no reciben luz que atraviesa decorado y público
  (pared derecha 88 → 30, path tracing 25). Suelo y decorado mate; las tarimas oscuras siguen
  brillantes.
- Las revisiones de documento son únicas por documento: abrir otro show ya no deja la vista o el
  render con la imagen anterior. El visor redibuja al mover una reproducción en pausa o al quedarse el
  último look de la consola, dibuja el último paso de un movimiento y no dibuja minimizado. El haze
  deja de contar como animación al llegar al 1 % de su nivel final; la biblioteca gira a 30 fps.

- Ventana de render realista rehecha (`apps/desktop/src/render_window.rs`): cámara propia (seguir el
  visor, libre con ratón o una cámara del show), objetivo en mm, exposición manual o automática con
  compensación, estilos de cámara, balance de blancos, contraste, saturación, curva de altas luces,
  bloom, viñeta, resolución interna, límite de fps y «Guardar imagen…». Solo dibuja cuando algo cambia.
- Fotorrealista: refina una copia congelada de la escena (antes el vídeo de las pantallas LED, el haze o
  el DMX lo reiniciaban en cada frame y nunca pasaba de la primera muestra); por defecto 256 muestras;
  filtro de ruido que respeta bordes (normal y distancia del primer impacto, varianza por píxel), que se
  retira solo al converger (`RenderOptions::path_denoise`, `--no-denoise`).
- Renderer: `RenderOptions::look` (`Look`: balance de blancos, contraste, saturación, viñeta,
  compensación de la autoexposición) aplicado antes de la curva; CLI `--white-balance`, `--contrast`,
  `--saturation`, `--vignette`, `--ae-comp`. Autoexposición por histograma ponderado al centro (descarta
  el 40 % más oscuro y el 5 % más brillante) y adaptación por tiempo, no por frame.
  `Renderer::read_output` lee el último frame sin volver a dibujarlo.
- Escritorio, consumo: la app ya no se repinta a la frecuencia del monitor sin parar (mandaba el título
  de la ventana en cada frame y eso pedía otro); con el show animado el visor dibuja a 60 fps como mucho
  y con la escena quieta no vuelve a dibujar.

- Renderer, CPU: `build()` es incremental (reutiliza las instancias de cada objeto mientras no cambie
  él, su matriz mundo, su selección ni su modelo; solo se reescriben las que cambian y el buffer de
  instancias solo se sube si algo cambió), la cámara solo dibuja las instancias dentro de su frustum
  (las sombras siguen viendo todas) y una pantalla LED sin píxeles ya no reserva una textura oscura
  por frame.
- Render realista: sombreado PBR (GGX, Smith, Fresnel de Schlick, difuso con conservación de energía) con rugosidad/metalicidad por superficie, ambiente de cielo/suelo con especular aproximado (split-sum) y pantallas LED que iluminan la escena como luces de área (color medio de sus píxeles, sin sombras).
- Modos de render de análisis (`--mode lux_map|clay|wireframe|beams_only` en la CLI; selector en la
  ventana de render realista del escritorio): mapa de iluminancia en falso color con escala fija
  de 10 a 10 000 lx y leyenda, arcilla gris con luz y sombras sin haze, alambre sobre relleno
  oscuro (necesita `POLYGON_MODE_LINE`; sin él cae al sombreado de trabajo) y solo haces y lentes
  sobre negro.
- Render realista: TAA (jitter Halton, historia reproyectada con recorte de vecindad en YCoCg, reinicio
  en cortes de cámara y cambios de tamaño) que además acumula el haze en el tiempo, de modo que el
  volumen usa la mitad de muestras por frame con menos ruido; tonemapper seleccionable (`ToneMapper`:
  ACES, AgX, Khronos PBR Neutral, por defecto Neutral), dither triangular antes del 8 bit sRGB y
  autoexposición opcional (`RenderOptions::auto_exposure`, apagada por defecto). Las capturas fijas
  acumulan 16 frames jitterizados. CLI: `--tonemap`, `--auto-exposure`, `--no-taa`; ventana de render
  realista: selector de tonos y «Exposición auto».
- Modo Realista: iluminación global en espacio de pantalla (`screen_space.rs`, `screen_space.wgsl`).
  GTAO sobre el término ambiente (los focos no se ocluyen), rebote difuso de un paso (el punto caliente
  del suelo tiñe lo que tiene cerca) y reflejos en suelo, tarimas oscuras y metales. Media resolución y
  filtro bilateral, ~0,4 ms de GPU a 1080p en el show de Tomorrowland; activado en Medium o más
  (`RenderOptions::{ssao, ssgi, ssr}` para apagarlos). El prepase de profundidad escribe un G-buffer
  pequeño (normal, albedo, rugosidad); el modo Trabajo no cambia.
- Render fotorrealista por path tracing progresivo (`RenderMode::PathTraced`): compute shader con BVH de dos
  niveles construido en CPU, luz directa de los focos fotométricos y pantallas LED, rebotes, haze de
  dispersión simple y acumulación que se reinicia al cambiar cámara, escena u opciones. CLI:
  `gnom3d-cli render … --mode path_traced --spp N` (256 por defecto); escritorio: botón «Fotorrealista» en la
  ventana de render (tope de 1024 muestras). Límites en `FEATURES.md`.
- Sombras del modo realista: atlas de sombras con presupuesto por calidad (Medium: 112 mapas en 46 MB,
  tiles de 1024 a 128 px) para las luces más importantes (intensidad × cobertura en pantalla ÷
  distancia, con histéresis) en lugar de las primeras 48 de la escena; un mapa solo se redibuja si
  cambió su luz o los casters de su frustum; filtro PCSS (penumbra por el radio de la lente, 8 taps
  rotados) con sesgo adaptado a la pendiente en lugar del offset fijo de 3 cm; los cuerpos de foco
  proyectan sombra como su caja envolvente (salvo para la luz que sale de ellos); el descarte de
  casters usa una rejilla en planta.
- Escenografía, rigging y sonido genéricos (paramétricos, sin marcas ni pesos inventados): truss
  triangular, plano y tubo, truss curvo y círculos (`arc_radius`); torre de ground support con sleeve
  block, motor de cadena, trípode; tarima modular (faldón, ruedas), rampa, barandilla, valla
  antiavalancha, atril, mesa, carpa; telones (plisado, liso/ciclorama, cortina de hilo, gasa); line
  array, subgrave, monitor y altavoz; columna. En biblioteca, inspector, MCP, informes (familias
  Rigging, Escenografía y Sonido), planos y MVR. Las plantillas de teatro, club, pabellón y exterior
  los usan, y `tools/showcase/festival.py` monta un festival con todos (`shows/festival.g3d`).
- MCP `project_get_info`: `counts` cuenta todos los tipos de objeto.
- Panel izquierdo más limpio: sin la nube de botones de estructuras (están en la Biblioteca, filtro
  Estructuras); «Guardar cámara desde esta vista» pasa al menú Ver.
- Showcase `tools/showcase/tomorrowland.py`: aproximación del MainStage de Tomorrowland 2026
  (140 × 43 m, 232 altavoces, los 307 Ayrton documentados con sustitutos de la librería), con
  fuentes citadas y lo estimado marcado. Sus arcos LED se trocean en varias pantallas (~4 px/m) y
  muestran un único panorama continuo.
- Pantallas LED: la carcasa queda 6 cm detrás de la cara emisiva; con 3 mm se rayaban (z-fighting)
  vistas a más de ~50 m.

- Rendimiento: el show de estadio (407 focos, 1101 haces, DMX en directo) pasa de 8–12 fps a 100–240
  fps en la app. Volumen a media resolución con reescalado bilateral, muestras adaptativas por tramo de
  haz, haze local evaluado solo donde lo cruza el rayo, sombras sin cuerpos de focos y con descarte por
  frustum, prepase de profundidad, culling de conos que pasan detrás de la cámara, y repintado en cada
  vsync (antes se quedaba en ~30 fps). Misma imagen (brillo medio 140,48 → 140,55).
- `gnom3d-cli bench --show <archivo.g3d> [--camera NOMBRE] [--out PNG]`: benchmark de un show real con
  tiempo de GPU por pase; `GNOM3D_PROFILE=1` (o `=gpu`) en el escritorio imprime fps y tiempos por etapa.

- Biblioteca de focos reales: 479 tipos de 98 marcas (Clay Paky, Robe, Martin, ARRI, Chauvet, Shehds…)
  convertidos de Open Fixture Library (MIT) con sus modos DMX, ruedas de color, gobos, prismas y celdas de
  píxel. Selector de marca en la Biblioteca. Sin láseres, humo ni pirotecnia.
- Modelos 3D por familia: 11 modelos detallados y ligeros (spot, beam, wash LED, barra móvil, PAR LED,
  PAR64, barra LED, panel, cegadora, estrobo, recorte) que se estiran al tamaño de cada foco; las celdas
  LED de la cara se generan según el foco (anillos, rejilla o línea) y siguen el pixel mapping por DMX.
- Canales Ámbar, Lima y UV (tinte aproximado), también en GDTF (`ColorAdd_RY/GY/UV`).
- Informes: color por tipo de luminaria (mismo color y letra en equipo, patch y planos); dossier
  rediseñado con portada, índice, secciones numeradas, totales, barra de canales por universo y tabla
  de cargas en truss; logo propio en portada, cabeceras y cajetín (**Archivo › Logo de los informes…**,
  `gnom3d-cli logo`).
- Informes en PDF final: `dossier.pdf` (A4: resumen, equipo, patch por universo, comprobaciones, y
  los planos en A3), `planta.pdf` y `alzado.pdf` (A3 a escala normalizada, leyenda con letra por tipo,
  cajetín) y `patch.csv` para Excel en español (`;`, BOM, universo y canal separados). Sustituyen a
  `rider.md`/`plot.svg`/`elevation.svg` en la CLI, el escritorio y `show_paperwork`.
- Rendimiento: la intensidad de pico de cada haz se cachea por ángulo (idéntica bit a bit); con 1000
  luces en Medium, de 11,5 a 7,1 ms por frame y de 5,6 a 1,4 ms de CPU.
- ARCHITECTURE.md: grafo real de crates y tabla de módulos.
- Pantallas LED con contenido: una imagen o un clip de PNG (en bucle a N fps) que se ve hasta que
  llega DMX a la pantalla. Se guarda en el `.g3d` (máx. 24 MiB). Inspector › **Contenido** y MCP `venue_set_screen_media`.
- Informes: alzado frontal (`elevation.svg`) además de la planta; **Archivo › Exportar informes…** en el
  escritorio; las comprobaciones dan la carga colgada en cada truss (kg y kg/m, para comparar con la tabla
  del fabricante) y avisan de pantallas LED y máquinas sin patch. MCP: `report_get` `elevation_svg`,
  `report_export` con `view`, y los prompts `review_show` y `show_paperwork`.
- Correcciones tras revisión: dibujar el panel de atmósfera ya no recorta un viento o una densidad
  puestos por MCP; abrir otro show por MCP limpia la selección; mDNS ignora IPs de loopback, sin
  especificar o de grupo; recuentos de MCP y de `gnom3d-cli info` completos.
- Audio del show: una pista WAV que suena en sincronía con la grabación DMX abierta (el audio marca el
  tiempo) o con el timecode entrante (Art-Net, MIDI o LTC), con punto de inicio y saltos.
- Humo bajo y viento: una máquina puede ser de humo bajo (capa densa a ras de suelo que no llena la
  sala), y la atmósfera tiene viento (X/Z en m/s) que arrastra los penachos. Constantes estimadas.
  Un `.g3d` con atmósfera inválida (densidad no finita, viento excesivo) ya no se abre sin avisar.
- Nodos: **Buscar DMX-GNOME por mDNS** encuentra los nodos que anuncian `_dmxgnome._tcp` (nombre, IP y
  versión de firmware), aunque no contesten al ArtPoll. Solo consulta; nunca configura el nodo.
- Esquina de truss: bloque de unión genérico (~290 mm) para esquinas, T y cruces. Los extremos de
  truss se enganchan a sus caras al arrastrarlos. Sale en el rider y en el plano, y en MVR como un
  truss corto.
- Correcciones tras revisión:
  - Seguridad: el canal DMX de una máquina de haze sale siempre a 0, aunque un foco esté patcheado encima. `gnom3d-cli artnet-test` ya no
    puede encender una máquina real.
  - La máquina de haze sigue simulándose hasta llegar a su nivel final (antes se congelaba antes de
    tiempo a altas tasas de refresco, y con salidas bajas ni arrancaba).
  - Las luces que cubren toda la pantalla ya no se copian en cada mosaico. Una captura grande con muchas
    luces abiertas ya no puede pasar el límite de memoria de la GPU.
  - Copiar en matriz o duplicar por MCP una máquina de haze ya no repite su dirección DMX.
  - Al abrir otro proyecto, sus máquinas empiezan sin haze.
  - La hoja de patch incluye las máquinas de haze.
  - Capas: se rechazan los nombres con caracteres de control. La lista de capas tiene su propio
    desplazamiento. Seleccionar una capa deja fuera los objetos ocultos y bloqueados.
    `scene_list_objects` devuelve la capa.
  - Un `.g3d` guardado con caracteres de control en una capa se sigue abriendo (se quitan al cargar).
  - Abrir o crear otro show por MCP también reinicia las máquinas de haze.
- Capas: cada objeto puede ir en una capa (inspector y MCP). El explorador agrupa las capas para
  seleccionar, ocultar o bloquear todos sus objetos de una vez. Las capas de MVR se conservan al importar
  y se escriben al exportar.
- Máquina de haze: objeto con salida manual o por un canal DMX. Mientras funciona, llena la sala poco a
  poco y forma un penacho delante; al pararla, el haze se disipa. Los ritmos son estimados. Aparece en
  el rider y en el plano.
- Rendimiento: culling de luces por mosaicos de pantalla. Cada píxel solo calcula las luces cuyo cono
  (recortado en el suelo) cubre su mosaico; con 1000 luces a 1080p, de 23,5 a 11,4 ms por frame.
- Correcciones tras revisión:
  - GDTF: solo se decodifican las imágenes de la rueda de gobos (hasta 16, cada fichero una vez, como
    mucho 1024 px de lado), y en un MVR solo para los primeros 32 GDTF.
  - Alinear con un padre bloqueado vuelve a mover a sus hijos.
  - Si un `.g3d` no se puede abrir, los tipos de foco del show abierto quedan como estaban.
  - Las tablas de funciones de proyectos antiguos se migran (el primer rango pasa a empezar en 0)
    en lugar de impedir que el proyecto se abra.
  - `fixture_get_specifications` ya no vuelca los píxeles de los gobos al agente.
  - Al abrir un `.g3d` se aplican los mismos límites que a los comandos: público, haze, patch de focos
    (una dirección 0 ya no rompe el decodificado) y jerarquías de más de 64 niveles.
  - Las transformadas de la jerarquía ya no son recursivas.
  - Alinear o distribuir un padre junto con su hijo mueve al hijo una sola vez.
  - En modo de una celda, las barras olvidan los colores por celda.
  - CMY con rueda de color ya no aplica el color dos veces.
  - Más densidad de haze local nunca se ve más oscura.
  - Los nodos Art-Net se guardan con la IP real del remitente.
  - MVR: los `.glb` grandes se ignoran en vez de cancelar la importación, cada modelo se lee una vez
    y el truss se centra en su modelo.
  - GDTF: una tabla de funciones empieza siempre en DMX 0, y un estrobo de 1 Hz o menos sobrevive a la
    exportación.
- Gobos de imagen: al importar un GDTF se leen las imágenes de su rueda de gobos (`wheels/*.png`) y se
  proyectan en superficies y en el haze (64 × 64, escala de grises; hasta 16 por tipo y 32 por escena).
- Haze local: el objeto «Haze local» (`haze_volume`) añade densidad de haze en una caja con bordes
  suaves, sumada al haze general; se ven hasta 8 a la vez. En el visor se dibuja su contorno.
- Público: el objeto «Público» (`audience`) llena un área con gente de pie de alturas y ropa
  variadas (hasta 2000 personas), para ver escala y luz sobre el público. Solo visual: no entra en
  informes ni MVR.
- MVR con medidas: al exportar, cada truss, escenario, bloque, escalera y pantalla lleva una caja
  `.glb` con su tamaño (`<Geometry3D>`); al importar, el truss toma su longitud y los objetos su
  tamaño, en vez de 4 m y 1 m fijos.
- Exportar GDTF: `gnom3d-cli export-gdtf <tipo> <archivo.gdtf> [--project show.g3d]` y la
  herramienta MCP `fixture_type_export_gdtf` escriben un GDTF 1.2 con modos, canales, tablas de
  funciones, ruedas y datos del haz. Al importar GDTF también se leen `Iris` y `Gobo1Rotate` lineal.
- GDTF: obturador/estrobo (`Shutter1`), gobo (`Gobo1`, con giro de `Gobo1SelectSpin`) y prisma
  (`Prism1`, con giro de `Prism1Rotate`) se leen de su tabla de funciones (`ChannelFunction` y
  `ChannelSet`) en vez de quedar sin simular. Los gobos usan el número de ranura con los gobos
  genéricos de GNOM3D; las imágenes del GDTF no se usan.
- Timecode MIDI (MTC) y audio LTC: recepción pasiva de MTC (mensajes *quarter-frame* `0xF1` con
  desfase de 2 fotogramas y *full-frame* SysEx `F0 7F … 01 01 … F7`, vía `midir`) y de SMPTE LTC
  desde una entrada de audio (biphase-mark, trama de 80 bits con sincronismo `0x3FFD` y soporte
  24/25/29.97 DF/30 fps, vía `cpal`). Las tres fuentes alimentan el mismo indicador de la barra de
  estado con su origen (`TC Art-Net`, `TC MIDI`, `TC LTC`). Nueva sección **Timecode** en **En vivo**
  con selector de origen (`Art-Net` por defecto, `MIDI`, `LTC` y `Ninguno`), lista de puertos MIDI /
  entradas de audio (solo se abren al elegir un dispositivo), lectura actual y avisos claros si no hay
  dispositivos o permisos. Las grabaciones `.g3drec` siguen guardando solo DMX (no timecode).
- Focos multipíxel (Fase 3): soporte para luminarias con `N` celdas RGB/RGBW direccionables por
  separado (`CellRed`/`CellGreen`/`CellBlue`/`CellWhite`, con límite de validación de 128 celdas y
  `cell_colors` con `serde(default)` compatible con `.g3d` previos). Nuevo tipo genérico estimado
  `LED Pixel Bar RGBW 1 m (8 cells)` (`generic.pixelbar`, modos de 32, 33 y 5 canales) y modos
  píxel de 36 y 37 canales en `LED Batten RGB 1 m (12 cells)` (`generic.ledbar`). Cada celda se
  dibuja como segmento emisivo propio y emite su propia luz conservando el flujo total (agrupando a
  16 emisores si un tipo importado supera las 16 celdas).
- Pantalla LED DMX (Fase 7): nuevo objeto de escena `led_screen` con ancho/alto en metros y rejilla
  de píxeles acotada (hasta `64×36`). Recibe RGB por píxel en orden de filas a partir de su
  dirección DMX, saltando automáticamente a universos consecutivos (`170` píxeles por universo sin
  partir píxeles, canales 511–512 libres). Se dibuja como plano emisivo texturizado sobre carcasa
  oscura, subiendo la textura RGBA8 sRGB a la GPU solo cuando cambian los píxeles. Integrada en los
  botones de añadir y la Biblioteca, el inspector (tamaño, resolución y patch), el panel Patch, la
  detección de conflictos, informes (`gnom3d-reports`), `gnom3d-cli artnet-test` y MCP
  (`venue_create_led_screen`, `scene_create_object`/`scene_update_object`, 42 herramientas).
- Color sustractivo y ruedas de color: nuevos atributos `Cyan`, `Magenta`, `Yellow`, `Cto` (mezcla
  lineal hacia blanco cálido ~3200 K) y `ColorWheel` (ranuras discretas validadas por rango DMX y
  color sRGB lineal, sin colores partidos ni giro continuo). Dos nuevos tipos genéricos estimados en
  la biblioteca: `CMY Moving Spot (600 W class)` (CMY + CTO) y `Discharge Moving Spot, Colour Wheel
  (250 W class)` (rueda de 8 ranuras). El importador GDTF mapea `ColorSub_C`/`M`/`Y`, `CTO` y
  `Color1` convirtiendo CIE xyY de cada ranura a sRGB lineal.
- Jerarquías de objetos (padre/hijo): cualquier objeto puede colgar de otro (`parent`, compatible con
  `.g3d` anteriores) para que los focos colgados en un truss se muevan y giren con él. Comando
  `SetParent` con deshacer y protección frente a ciclos; borrar un padre conserva la posición mundial
  de sus hijos y deshacer restaura el vínculo. Las plantillas cuelgan sus focos en los trusses que
  les corresponden, el explorador muestra los hijos sangrados bajo su padre, el inspector añade el
  selector «Colgar de» y MCP expone `scene_set_parent` (y `parent`/`world_position` en listados).
- Entrada DMX: varias fuentes en el mismo universo se mezclan HTP (por defecto) o LTP, siempre dentro
  de la prioridad más alta; como mucho 8 fuentes por universo. Al perder la señal se mantiene el
  último look, igual que un nodo DMX-GNOME; «Soltar el último look» vuelve al estado del show.
- Plantillas de club, pabellón y exterior (menú Archivo, `gnom3d-cli new --template`, MCP), con
  ground support: torres de truss con cabecera y torres laterales con washes.
- Registro de tipos de foco en tiempo de ejecución: los tipos importados viajan dentro del `.g3d`
  (comando `SetFixtureType`, con deshacer) y se validan como datos no confiables.
- GDTF: lector (`gnom3d-gdtf`) e importación de focos reales desde la biblioteca («Importar GDTF…»),
  `gnom3d-cli import-gdtf` y la herramienta MCP `fixture_type_import_gdtf`. Se simulan pan, tilt,
  dimmer, RGB(W), zoom y frost; los demás canales conservan su dirección y se avisa de ellos.
- Grabación de sesiones DMX: «Grabar» en En vivo guarda lo que llega por la red (`.g3drec`, solo
  cambios) y «Abrir grabación…» lo reproduce con barra de tiempo, sin consola.
- Timecode: GNOM3D muestra el ArtTimeCode de la consola en la barra de estado; el emisor de pruebas
  de la CLI lo manda a 25 fps.
- MVR: importar y exportar (Archivo, `gnom3d-cli import-mvr`/`export-mvr`, MCP `scene_import_mvr` y
  `project_export_mvr`). Los GDTF incluidos en un MVR se importan como tipos.
- Distribución: flujo de release para Windows, Linux y macOS al publicar una etiqueta `v*` (archivos
  con suma SHA-256) y scripts de benchmark (`scripts/bench.ps1`, `scripts/bench.sh`).
- Haz medido: un archivo IES o LDT del fabricante sustituye la curva genérica del haz en el render
  y en el cálculo de lux (inspector «Aplicar fotometría IES/LDT…», `gnom3d-cli apply-ies`, MCP
  `fixture_apply_photometry`). Zoom, frost e iris lo escalan; el tipo derivado viaja en el `.g3d`.
- Nodos: «Buscar nodos» en En vivo lista los nodos Art-Net que contestan al ArtPoll y marca los
  DMX-GNOME; «Leer estado» muestra su modo, universo, mezcla, fuentes y destino (`GET /api/status`).
  Solo lectura: la configuración del nodo se cambia en su propia web («Abrir su web»).
- Informes: MCP `report_get` y `report_export`; `gnom3d-cli report` genera rider (Markdown), hoja de patch (CSV) y plano en planta (SVG).
- Fotometría medida (`gnom3d_core::ies`): lectores para IESNA LM-63 (`.ies`, 1986 sin cabecera, 1991,
  1995 y 2002; tipo C, `TILT=NONE`) y EULUMDAT (`.ldt`, `Isym` 0–4) con validación estricta de entrada
  no confiable, perfil axial, ángulos de haz/campo (50 % / 10 %) e integración de lúmenes totales.

## 0.4.0 — 2026-12-15 — óptica (Fase 3, parte 1)

- Estrobo, iris, frost, gobos con rotación y prisma de 3 caras, dibujados en superficies y en los
  haces dentro de la niebla. Los 5 gobos son procedurales (sin imágenes que licenciar). El frost
  ensancha el haz conservando los lúmenes y suaviza los bordes; el iris lo estrecha sin subir el
  centro. Los valores de óptica de los tipos genéricos son estimaciones, como el resto de sus datos.
- Modos DMX «Extended» en el spot (16 canales), beam (12) y wash (12, con frost); la consola externa
  mueve la óptica. Selector de modo en el inspector. Convención de canales documentada en `dmx.rs`.
- Inspector: sección Óptica; muestras de color en su propia fila para no ensanchar el panel.
- MCP: `fixture_set_attributes` acepta `strobe_hz`, `iris`, `frost`, `gobo`, `gobo_rpm`, `prism`,
  `prism_rpm`.

## 0.3.0 — 2026-12-15 — usabilidad y editor (Fase 2, parte 1)

- GNOM3D es un visualizador: el DMX llega de fuera. Entrada sACN (E1.31) junto a Art-Net, las dos
  escuchando desde el arranque (solo reciben). sACN por unicast o multicast (se une a los grupos de
  los universos patcheados), respeta Stream_Terminated e ignora datos de preview. Si dos fuentes
  mandan al mismo universo gana la de mayor prioridad (Art-Net = 100); una fuente que calla 2,5 s
  deja de mandar. Nuevo espacio «En vivo» (tecla 2) con entradas y estado por universo; insignias
  SACN IN / ART-NET IN en la barra de estado. `gnom3d-cli artnet-test --sacn` emite sACN.
- Fuera la programación tipo consola: sin cues, GO ni panel Luces (y sin `cue_record`/`cue_go` en
  MCP: 34 herramientas). Los proyectos guardados con cues siguen abriendo. El ajuste manual de focos
  sigue en el inspector, ahora con muestras de color.

- Interfaz rehecha con el sistema visual de DMX-GNOME (`theme.rs` + guía STYLE.md): fondo casi
  negro, grises neutros y naranja solo para lo activo; toda la interfaz en español. Barra superior
  con menús, espacios de trabajo (1–4), nombre del proyecto e insignia SIMULACIÓN; inspector por
  secciones plegables con valores en % y unidades; panel de patch con monitor DMX en 000–255;
  barra de estado coloreada. Los atajos ya no se bloquean tras pulsar un botón (solo al escribir);
  Esc cierra la Biblioteca, que ahora se puede mover y redimensionar (antes crecía sola hasta
  ocupar la pantalla).

- Biblioteca (tecla L): ventana con miniaturas 3D reales de cada foco, estructura y modelo importado,
  vista previa 3D giratoria con el haz en niebla, especificaciones y una acción principal: «Añadir a
  la escena» o «Colgar en <truss>», que rellena el siguiente hueco libre de 60 cm del truss.
- Visor: luz de sala de 12 lux con contorno suave y fondo gris azulado oscuro; truss, escenario y
  cuerpos de focos se leen sin lavar los haces.
- Explorador de escena agrupado por tipo (plegable, con contador, «Seleccionar los N» y búsqueda).
- Bloom: las lentes brillantes generan un halo suave (cadena de mips HDR con ponderación Karis para
  que un emisor muy intenso no vele la imagen).
- Luz de trabajo: ahora es un downlight blanco real sobre el escenario (caída física, sin brillo en
  la niebla) en vez de una luz ambiente que lavaba toda la escena y apagaba los haces.
- Escritorio: barra de herramientas del viewport, ayuda «?», menú contextual, Ctrl+A, panel de
  iluminación para la selección o todos los aparatos (dimmer, zoom, pan, tilt, color, presets),
  edición de un aparato aplicada a toda la selección, herramienta de medición (M).
- Editor: alinear/distribuir, arrays lineales y circulares, escaleras y gradas (`steps`), paredes,
  unión magnética de extremos de truss, plantilla de teatro.
- MCP: `scene_arrange`, `scene_array`, plantilla `theatre` (34 herramientas).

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
