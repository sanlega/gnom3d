//! Spanish for the text of `core`, `gdtf` and `mvr`.

pub(crate) static ES: &[(&str, &str)] = &[
    // core/src/ground.rs
    ("there is no ground below", "no hay suelo debajo"),
    (
        "nothing to rest: choose unlocked objects that can stand on the ground",
        "nada que apoyar: elige objetos sin bloquear que puedan ir en el suelo",
    ),
    // core/src/ies.rs
    ("{notes} Measured photometry: {file} ({source}).", "{notes} Fotometría medida: {file} ({source})."),
    // core/src/scene.rs
    ("box", "cuadrado"),
    ("triangular", "triangular"),
    ("flat (ladder)", "plano (escalera)"),
    ("pipe", "tubo"),
    ("pleated curtain", "telón plisado"),
    ("flat cloth / cyclorama", "tela lisa / ciclorama"),
    ("string curtain", "cortina de hilo"),
    ("gauze", "gasa"),
    ("speaker", "altavoz"),
    ("subwoofer", "subgrave"),
    ("floor monitor", "monitor de suelo"),
    // core/src/splat.rs
    ("unknown format: use .ply, .splat or .spz", "formato no reconocido: usa .ply, .splat o .spz"),
    ("cannot read {path}: {e}", "no se puede leer {path}: {e}"),
    ("{path} is larger than 4 GB", "{path} pasa de 4 GB"),
    ("the capture is empty", "la captura está vacía"),
    ("the capture has {n} splats; the maximum is {max}", "la captura tiene {n} splats; el máximo es {max}"),
    ("PLY without a header", "PLY sin cabecera"),
    ("PLY without data", "PLY sin datos"),
    ("only binary PLY files are supported (binary_little_endian)", "solo se admiten PLY binarios (binary_little_endian)"),
    (
        "compressed SuperSplat PLY: export it as a plain PLY or as .spz",
        "PLY comprimido de SuperSplat: expórtalo como PLY normal o como .spz",
    ),
    ("PLY with other elements before the vertices", "PLY con otros elementos antes de los vértices"),
    ("PLY with lists in the vertices", "PLY con listas en los vértices"),
    ("unknown PLY type: {t}", "tipo PLY desconocido: {t}"),
    ("the PLY property {name} must be float", "la propiedad {name} del PLY debe ser float"),
    (
        "the PLY is not a gaussian splat: {name} is missing (is it a point cloud?)",
        "el PLY no es un gaussian splat: falta {name} (¿es una nube de puntos?)",
    ),
    ("truncated PLY", "PLY truncado"),
    ("corrupt .splat: the size is not a multiple of 32", ".splat corrupto: el tamaño no es múltiplo de 32"),
    ("truncated SPZ", "SPZ truncado"),
    ("corrupt SPZ: {e}", "SPZ corrupto: {e}"),
    ("SPZ version {version} is not supported", "versión {version} de SPZ no admitida"),
    ("the compressed file is not a supported SPZ", "el archivo comprimido no es un SPZ admitido"),
    ("position scale", "escala de posiciones"),
    ("the capture has no size", "la captura no tiene tamaño"),
    ("no solid surfaces found in the capture", "no se encuentran superficies sólidas en la captura"),
    ("object not found", "objeto no encontrado"),
    ("it is not a captured environment", "no es un entorno capturado"),
    ("the capture changed while it was being rotated", "la captura ha cambiado mientras se giraba"),
    ("mark two separate points and give a distance greater than zero", "marca dos puntos separados y da una distancia mayor que cero"),
    ("cannot write {path}: {e}", "no se puede escribir {path}: {e}"),
    ("damaged capture file", "archivo de captura dañado"),
    // gdtf/src/convert.rs
    ("body dimensions", "dimensiones del cuerpo"),
    ("beam angle", "ángulo de haz"),
    ("luminous flux", "flujo luminoso"),
    ("power", "potencia"),
    ("weight", "peso"),
    (
        "Attributes with a channel but not simulated (their function tables depend on each fixture): {list}",
        "Atributos con canal pero sin simular (sus tablas de funciones dependen de cada foco): {list}",
    ),
    (
        "Gobos: the GDTF has no readable gobo images; GNOM3D's generic gobos are used",
        "Gobos: el GDTF no trae imágenes de gobo legibles; se usan los gobos genéricos de GNOM3D",
    ),
    (
        "Gobos: {n} images from the GDTF wheel (64 × 64, greyscale)",
        "Gobos: {n} imágenes de la rueda del GDTF (64 × 64, en escala de grises)",
    ),
    ("Estimated from the generic type: {list}", "Estimado a partir del tipo genérico: {list}"),
    ("Imported from GDTF. {warnings}", "Importado de GDTF. {warnings}"),
    // mvr/src/lib.rs
    ("More than {n} GDTF: the rest use the generic gobos", "Más de {n} GDTF: los siguientes usan los gobos genéricos"),
    ("{name}: invalid GDTF: {e}", "{name}: GDTF no válido: {e}"),
];
