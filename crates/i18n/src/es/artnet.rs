//! Spanish for the text of `artnet`.

pub(crate) static ES: &[(&str, &str)] = &[
    // lib.rs
    ("None", "Ninguno"),
    // audio.rs
    ("not a WAV file", "no es un fichero WAV"),
    ("WAV without a “fmt” header", "WAV sin cabecera «fmt»"),
    ("WAV without data", "WAV sin datos"),
    ("Unsupported WAV: {channels} channels at {rate} Hz", "WAV no admitido: {channels} canales a {rate} Hz"),
    (
        "Unsupported WAV: format {format} with {bits} bits (use PCM or 32-bit float)",
        "WAV no admitido: formato {format} de {bits} bits (usa PCM o float de 32 bits)",
    ),
    ("WAV too long (more than {min} min at 48 kHz)", "WAV demasiado largo (más de {min} min a 48 kHz)"),
    ("There is no audio output", "No hay salida de audio"),
    ("Audio output: {e}", "Salida de audio: {e}"),
    ("Unsupported audio output format ({format})", "Formato de salida de audio no admitido ({format})"),
    // ltc.rs
    (
        "No permission to use the audio input. Check the system's microphone permissions.",
        "Sin permiso para acceder a la entrada de audio. Revisa los permisos de micrófono del sistema.",
    ),
    ("The audio input is in use by another application.", "La entrada de audio está ocupada por otra aplicación."),
    ("The selected audio input is not available.", "La entrada de audio seleccionada no está disponible."),
    ("The audio device does not support a compatible capture: {err}", "El dispositivo de audio no admite captura compatible: {err}"),
    ("Audio error: {err}", "Error de audio: {err}"),
    ("The audio input “{name}” is no longer available.", "La entrada de audio «{name}» ya no está disponible."),
    ("Unsupported audio format ({format}).", "Formato de audio no admitido ({format})."),
    // mtc.rs
    ("Could not start the MIDI subsystem: {e}", "No se pudo iniciar el subsistema MIDI: {e}"),
    ("The MIDI port “{port}” is no longer available.", "El puerto MIDI «{port}» ya no está disponible."),
    ("Could not open the MIDI port “{port}”: {e}", "No se pudo abrir el puerto MIDI «{port}»: {e}"),
];
