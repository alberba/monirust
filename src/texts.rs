//! Every text of the window, in English and Spanish, except what is said of
//! macOS's own processes, which is in [`crate::known`].
//!
//! Each entry holds both languages, so a missing translation does not
//! compile, and neither does a placeholder that is not one of the entry's
//! arguments; the tests below find the rest. DESIGN.md (Languages) says how to
//! add one and which Spanish terms to use.

use std::fmt::Display;

use crate::lang::{Lang, Text, current};

/// Fixed texts: `NAME = "English", "Spanish";`.
macro_rules! texts {
    ($($(#[$meta:meta])* $name:ident = $en:literal, $es:literal;)*) => {
        $($(#[$meta])* pub const $name: Text = Text { en: $en, es: $es };)*

        #[cfg(test)]
        const TEXTS: &[Entry] = &[$(Entry {
            name: stringify!($name),
            args: &[],
            en: $en,
            es: $es,
        }),*];
    };
}

/// Texts with values: `name(a, b) = "English {a} {b}", "Spanish {b} {a}";`.
macro_rules! messages {
    ($($(#[$meta:meta])* $name:ident($($arg:ident),+) = $en:literal, $es:literal;)*) => {
        $($(#[$meta])* pub fn $name($($arg: impl Display),+) -> String {
            match current() {
                Lang::En => format!($en),
                Lang::Es => format!($es),
            }
        })*

        #[cfg(test)]
        const MESSAGES: &[Entry] = &[$(Entry {
            name: stringify!($name),
            args: &[$(stringify!($arg)),+],
            en: $en,
            es: $es,
        }),*];
    };
}

/// Texts that depend on a count, which comes first. In both languages only 1
/// is singular. The singular may leave `{count}` out.
macro_rules! plurals {
    ($($(#[$meta:meta])* $name:ident($count:ident $(, $arg:ident)*) {
        one: $en_one:literal, $es_one:literal;
        other: $en:literal, $es:literal;
    })*) => {
        $($(#[$meta])* pub fn $name($count: usize $(, $arg: impl Display)*) -> String {
            match (current(), $count) {
                (Lang::En, 1) => format!($en_one),
                (Lang::En, _) => format!($en),
                (Lang::Es, 1) => format!($es_one),
                (Lang::Es, _) => format!($es),
            }
        })*

        #[cfg(test)]
        const PLURALS_ONE: &[Entry] = &[$(Entry {
            name: stringify!($name),
            args: &[stringify!($count) $(, stringify!($arg))*],
            en: $en_one,
            es: $es_one,
        }),*];
        #[cfg(test)]
        const PLURALS_OTHER: &[Entry] = &[$(Entry {
            name: stringify!($name),
            args: &[stringify!($count) $(, stringify!($arg))*],
            en: $en,
            es: $es,
        }),*];
    };
}

texts! {
    // --- Menu bar ---
    ABOUT = "About monirust", "Acerca de monirust";
    CHECK_FOR_UPDATES = "Check for Updates…", "Buscar actualizaciones…";
    CHECK_AUTOMATICALLY = "Check for Updates Automatically", "Buscar actualizaciones automáticamente";
    LANGUAGE = "Language", "Idioma";
    SYSTEM_DEFAULT = "System Default", "Ajuste por omisión del sistema";
    SERVICES = "Services", "Servicios";
    HIDE = "Hide monirust", "Ocultar monirust";
    HIDE_OTHERS = "Hide Others", "Ocultar otras apps";
    SHOW_ALL = "Show All", "Mostrar todo";
    QUIT_MONIRUST = "Quit monirust", "Salir de monirust";
    EDIT = "Edit", "Edición";
    UNDO = "Undo", "Deshacer";
    REDO = "Redo", "Rehacer";
    CUT = "Cut", "Cortar";
    COPY = "Copy", "Copiar";
    PASTE = "Paste", "Pegar";
    SELECT_ALL = "Select All", "Seleccionar todo";
    FIND = "Find", "Buscar";
    VIEW = "View", "Visualización";
    HIDE_MACOS = "Hide macOS Processes", "Ocultar procesos de macOS";
    HIDE_APPLE = "Hide Apple Apps", "Ocultar apps de Apple";
    GET_INFO = "Get Info", "Obtener información";
    SEARCH_WEB = "Search the Web", "Buscar en internet";
    QUIT_PROCESS_MENU = "Quit Process…", "Salir del proceso…";
    QUIT_AND_REOPEN_MENU = "Quit and Reopen…", "Salir y volver a abrir…";
    QUIT_ABANDONED_MENU = "Quit Abandoned Processes…", "Salir de los procesos abandonados…";
    NEVER_ABANDONED = "Never Mark as Abandoned", "No marcar nunca como abandonado";
    WINDOW = "Window", "Ventana";
    MINIMIZE = "Minimize", "Minimizar";
    ZOOM = "Zoom", "Zoom";
    BRING_ALL_TO_FRONT = "Bring All to Front", "Traer todo al frente";
    HELP = "Help", "Ayuda";
    WHATS_NEW = "What's New", "Novedades";

    // --- Views and columns ---
    SUBTITLE = "All Processes by App", "Procesos por app";
    ALL = "All", "Todos";
    CPU = "CPU", "CPU";
    MEMORY = "Memory", "Memoria";
    DISK = "Disk", "Disco";
    NETWORK = "Network", "Red";
    ENERGY = "Energy", "Energía";
    NAME = "Name", "Nombre";
    CPU_PERCENT = "% CPU", "% CPU";
    CPU_TIME = "CPU Time", "Tiempo de CPU";
    THREADS = "Threads", "Subprocesos";
    COMPRESSED_MEMORY = "Compressed Memory", "Memoria comprimida";
    BYTES_WRITTEN = "Bytes Written", "Bytes escritos";
    BYTES_READ = "Bytes Read", "Bytes leídos";
    WRITE_RATE = "Write/s", "Escritura/s";
    READ_RATE = "Read/s", "Lectura/s";
    SENT_BYTES = "Sent Bytes", "Bytes enviados";
    RECEIVED_BYTES = "Received Bytes", "Bytes recibidos";
    SENT_RATE = "Sent/s", "Envío/s";
    RECEIVED_RATE = "Received/s", "Recepción/s";
    POWER = "Power", "Potencia";
    PREVENTING_SLEEP = "Preventing Sleep", "Impedir entrada en reposo";
    PROCESSES = "Processes", "Procesos";
    PID = "PID", "PID";
    YES = "Yes", "Sí";
    NO = "No", "No";

    // --- Bottom panels, one label per line ---
    CPU_LABELS = "System:\nUser:\nIdle:", "Sistema:\nUsuario:\nInactivo:";
    MEMORY_LABELS = "Physical Memory:\nMemory Used:\nCached Files:\nSwap Used:",
        "Memoria física:\nMemoria usada:\nArchivos en caché:\nIntercambio usado:";
    PROCESSES_LABEL = "Processes:", "Procesos:";
    APPS_LABEL = "Apps:", "Apps:";
    HIDDEN_PROCESSES_LABEL = "Hidden:", "Ocultos:";
    HIDDEN_APPS_LABEL = "Hidden:", "Ocultas:";
    THREADS_LABEL = "Threads:", "Subprocesos:";
    DISK_LABELS = "Data Read/s:\nData Written/s:\nData Read:\nData Written:",
        "Datos leídos/seg.:\nDatos escritos/seg.:\nDatos leídos:\nDatos escritos:";
    NETWORK_LABELS = "Sent/s:\nReceived/s:\nData Sent:\nData Received:",
        "Envío/seg.:\nRecepción/seg.:\nDatos enviados:\nDatos recibidos:";
    POWER_LABELS = "Readable Processes:\nTheir Power:", "Procesos legibles:\nSu potencia:";
    BATTERY_CHARGE_LABEL = "Battery Charge:", "Carga restante:";
    TIME_REMAINING_LABEL = "Time Remaining:", "Tiempo restante:";
    TIME_UNTIL_FULL_LABEL = "Time Until Full:", "Tiempo para la carga completa:";
    BATTERY_STATUS_LABEL = "Battery Status:", "Estado de la batería:";
    CALCULATING = "Calculating…", "Calculando…";
    NOT_CHARGING = "Not Charging", "No se carga";
    FULLY_CHARGED = "Fully Charged", "Cargada";

    // --- Toolbar and table ---
    QUIT = "Quit", "Salir";
    QUIT_PROCESS = "Quit Process", "Salir del proceso";
    QUIT_TOOLTIP = "Quit the selected process or app", "Salir del proceso o de la app que se ha seleccionado";
    QUIT_ABANDONED = "Quit Abandoned Processes", "Salir de los procesos abandonados";
    SWITCH_VIEW = "Switch view", "Cambiar de visualización";
    SEARCH = "Search", "Buscar";
    FILTER = "Filter", "Filtrar";
    FILTER_OFF = "Hide macOS processes or Apple apps", "Ocultar procesos de macOS o apps de Apple";
    FILTER_MACOS = "Filter on: hiding macOS processes", "Filtro activado: se ocultan los procesos de macOS";
    FILTER_APPLE = "Filter on: hiding Apple apps", "Filtro activado: se ocultan las apps de Apple";
    FILTER_BOTH = "Filter on: hiding macOS processes and Apple apps",
        "Filtro activado: se ocultan los procesos de macOS y las apps de Apple";
    PROJECT = "Project", "Proyecto";
    /// What the macOS processes of a row work on.
    AREA = "Area", "Área";
    ABANDONED_MARK = " — Abandoned", " — Abandonado";
    NETWORK_UNAVAILABLE = "Per-process network figures are unavailable right now.",
        "Los datos de red de cada proceso no están disponibles en este momento.";

    // --- Quit sheets ---
    FORCE_QUIT = "Force Quit", "Forzar salida";
    CANCEL = "Cancel", "Cancelar";
    OK = "OK", "Aceptar";
    STILL_RUNNING = "Some processes are still running", "Algunos procesos siguen en ejecución";
    QUIT_ASKS_PROCESS = "Quit asks the process to close as it normally would.",
        "Salir pide al proceso que se cierre de la forma habitual.";
    QUIT_ASKS_APP = "Quit asks the app to close as it normally would.",
        "Salir pide a la app que se cierre de la forma habitual.";
    QUIT_ASKS_EACH = "Quit asks each process to close as it normally would.",
        "Salir pide a cada proceso que se cierre de la forma habitual.";
    QUIT_ASKS_EACH_BELOW = "Quit asks each process below to close as it normally would.",
        "Salir pide a cada proceso de la lista que se cierre de la forma habitual.";
    FORCE_QUIT_LOSS = "Force Quit stops it at once, and any unsaved changes are lost.",
        "Forzar salida detiene su ejecución al instante, y los cambios sin guardar se pierden.";
    AN_APP = "an app", "una app";
    ABANDONED_INFO = "monirust checks each selected process again, asks it to quit, and stops it by force a few seconds later if it is still running. Unsaved changes in them may be lost.",
        "monirust vuelve a comprobar cada proceso seleccionado, le pide que se cierre y, si unos segundos después sigue en ejecución, fuerza su salida. Los cambios sin guardar pueden perderse.";
    ABANDONED_DONE = "Abandoned processes", "Procesos abandonados";

    // --- Quit and Reopen ---
    QUIT_AND_REOPEN = "Quit and Reopen", "Salir y volver a abrir";
    APP_NOT_ASKED = "The app could not be asked to quit, and it is still running.",
        "No se ha podido pedir a la app que se cierre, y sigue en ejecución.";
    APP_CAME_BACK_INFO = "The copy you were asked about has already quit, and the new one was left open. To close it too, quit it again.",
        "La copia por la que se te preguntaba ya se ha cerrado, y la nueva sigue abierta. Para cerrarla también, vuelve a salir de la app.";
    APP_GONE = "The app has quit, but it is no longer in the folder it was opened from.",
        "La app se ha cerrado, pero ya no está en la carpeta desde la que se abrió.";

    // --- OrbStack's containers ---
    STOP_CONTAINER_MENU = "Stop Container…", "Detener contenedor…";
    STOP_CONTAINERS_MENU = "Stop Containers…", "Detener contenedores…";
    STOP = "Stop", "Detener";
    VIRTUAL_MACHINE = "Linux virtual machine (the rest)", "Máquina virtual de Linux (el resto)";
    VIRTUAL_MACHINE_IS = "What OrbStack's virtual machine uses beyond its containers: Linux itself, its cache and memory it has not returned to macOS yet.",
        "Lo que usa la máquina virtual de OrbStack aparte de sus contenedores: el propio Linux, su caché y la memoria que aún no ha devuelto a macOS.";
    NOTHING_DELETED = "Nothing is deleted: you can start them again from OrbStack or the terminal.",
        "No se borra nada: podrás volver a iniciarlos desde OrbStack o la terminal.";
    NOT_ALL_STOPPED = "Not every container was stopped", "No se han detenido todos los contenedores";
    HAS_STOPPED = "stopped", "detenido";
    WAS_GONE = "was no longer running", "ya no estaba en ejecución";
    HAS_RESTARTED = "left running, as it has started again since you were asked",
        "sigue en ejecución, ya que se ha vuelto a iniciar desde que se te preguntó";
    WAS_REFUSED = "still running, as OrbStack did not stop it", "sigue en ejecución, ya que OrbStack no lo ha detenido";
    NO_ANSWER_YET = "OrbStack has not answered yet, it may still be stopping",
        "OrbStack aún no ha respondido, puede que todavía se esté deteniendo";
    CONTAINER = "Container", "Contenedor";
    IMAGE = "Image", "Imagen";
    STATE = "State", "Estado";
    RUNNING = "Running", "En ejecución";
    PAUSED = "Paused", "En pausa";
    CONTAINER_GONE = "This container is no longer running. Showing the last known information.",
        "Este contenedor ya no está en ejecución. Se muestra la última información conocida.";
    CONTAINERS_GONE = "These containers are no longer running. Showing the last known information.",
        "Estos contenedores ya no están en ejecución. Se muestra la última información conocida.";

    // --- Information sheet ---
    IDENTITY = "Identity and Origin", "Identidad y origen";
    PROVENANCE = "Signature and Provenance", "Firma y procedencia";
    USAGE = "Usage", "Uso";
    USAGE_OF_PROCESS = "Usage of This Process", "Uso de este proceso";
    USAGE_WITH_STARTED = "Total with the Processes It Started", "Total con los procesos que ha iniciado";
    APP = "App", "App";
    BRANCH = "Branch", "Rama";
    PARENT_PROCESS = "Parent Process", "Proceso principal";
    RESPONSIBLE_PROCESS = "Responsible Process", "Proceso responsable";
    USER = "User", "Usuario";
    WHAT_IT_DOES = "What It Does", "Qué hace";
    READING_MANUAL = "Reading the system manual…", "Consultando el manual del sistema…";
    NOT_KNOWN = "Not known", "No se sabe";
    EXECUTABLE_PATH = "Executable Path", "Ruta ejecutable";
    ARGUMENTS = "Arguments", "Argumentos";
    STARTED = "Started", "Inicio";
    RUNNING_TIME = "Running Time", "Tiempo en ejecución";
    SIGNATURE = "Signature", "Firma";
    BUNDLE_IDENTIFIER = "Bundle Identifier", "ID del paquete";
    BUNDLE_PATH = "Bundle Path", "Ruta del paquete";
    VERSION = "Version", "Versión";
    FOLDER = "Folder", "Carpeta";
    PROCESS = "Process", "Proceso";
    APPLICATION = "Application", "Aplicación";
    MACOS_GROUP = "macOS group", "Grupo de macOS";
    PROGRAM_GROUP = "Program group", "Grupo de programas";
    PROCESS_EXITED = "This process has exited. Showing the last known information.",
        "Este proceso ha terminado. Se muestra la última información conocida.";
    PROCESSES_EXITED = "These processes have exited. Showing the last known information.",
        "Estos procesos han terminado. Se muestra la última información conocida.";
    APP_EXITED = "This app is no longer running. Showing the last known information.",
        "Esta app ya no está en ejecución. Se muestra la última información conocida.";
    SHOW_IN_FINDER = "Show in Finder", "Mostrar en el Finder";
    QUIT_MORE = "Quit…", "Salir…";
    CLOSE = "Close", "Cerrar";
    AD_HOC = "Ad hoc", "Ad hoc";
    UNSIGNED = "Unsigned", "Sin firmar";

    // --- Language ---
    REOPEN_INFO = "The language changes when monirust opens again. The view, its order and its columns are kept.",
        "El idioma cambia al volver a abrir monirust. Se conservan la visualización, su orden y sus columnas.";
    REOPEN_BY_HAND = "The language changes the next time you open monirust.",
        "El idioma cambia la próxima vez que abras monirust.";
    REOPEN_NOW = "Reopen Now", "Volver a abrir ahora";
    LATER = "Later", "Más tarde";
    REOPEN_FAILED = "monirust could not be reopened", "No se ha podido volver a abrir monirust";

    // --- Updates ---
    UPDATE = "Update", "Actualizar";
    UPDATE_AVAILABLE = "Update Available", "Actualización disponible";
    NOT_NOW = "Not Now", "Ahora no";
    CHECK_FAILED = "Could not check for updates", "No se han podido buscar actualizaciones";
    NO_NOTES = "A new version is ready to download.", "Hay una nueva versión lista para descargar.";
    UPDATE_BY_HAND = "To update by hand, run this command in Terminal:",
        "Para actualizar a mano, ejecuta este comando en Terminal:";
    UP_TO_DATE = "monirust is up to date", "monirust está actualizado";
    DOWNLOADING = "Downloading and verifying the update…", "Descargando y verificando la actualización…";
    NOT_UPDATED_YET = "The update has not started", "La actualización no ha empezado";
    UPDATE_AFTER_REOPEN = "monirust is waiting for an app to quit so it can open it again, and updating would interrupt that. Try again in a moment.",
        "monirust está esperando a que se cierre una app para volver a abrirla, y la actualización lo interrumpiría. Inténtalo de nuevo en un momento.";
    UPDATE_FAILED = "The update could not be installed", "No se ha podido instalar la actualización";
    NOT_FOUND = "GitHub has no published release at that address (HTTP 404).",
        "GitHub no tiene ninguna versión publicada en esa dirección (HTTP 404).";
    UNEXPECTED_RESPONSE = "GitHub sent an unexpected response.", "GitHub ha enviado una respuesta inesperada.";
    NO_ANSWER = "GitHub did not answer.", "GitHub no ha respondido.";
    NO_DATA = "GitHub sent no data.", "GitHub no ha enviado datos.";
    INVALID_ADDRESS = "The request address is not valid.", "La dirección de la solicitud no es válida.";
    CURL_OUTPUT = "curl output could not be opened.", "No se ha podido abrir la salida de curl.";
    UNREADABLE_RESPONSE = "GitHub sent a response monirust could not read.",
        "GitHub ha enviado una respuesta que monirust no puede leer.";
    NO_VERSION = "GitHub sent a release without a version.", "GitHub ha enviado una publicación sin versión.";
    NO_CHECKSUM = "The release did not publish a valid SHA-256 checksum.",
        "La publicación no incluye una suma de comprobación SHA-256 válida.";
    CHECKSUM_MISMATCH = "The downloaded monirust.zip does not match the SHA-256 checksum published with the release.",
        "El archivo monirust.zip descargado no coincide con la suma de comprobación SHA-256 publicada con la versión.";
    NO_PARENT_FOLDER = "The app bundle has no parent folder.", "El paquete de la app no está en ninguna carpeta.";
    NO_BUNDLE_IN_ARCHIVE = "The update archive did not contain a monirust app bundle.",
        "El archivo de la actualización no contiene la app monirust.";
    UNPACKED_MISSING = "The unpacked app bundle is missing.", "Falta la app descomprimida.";
}

messages! {
    // What the system manual says of a macOS process. The manual is only in
    // English.
    manual_says(text, page) = "The system manual says: “{text}” — {page}",
        "El manual del sistema dice, en inglés: “{text}” — {page}";

    search_web_for(name) = "Search the Web for “{name}”", "Buscar “{name}” en internet";
    whats_new_in(version) = "What's New in monirust {version}", "Novedades de monirust {version}";
    readable_of(readable, total) = "{readable} of {total}", "{readable} de {total}";
    readable_only(power) = "{power}, readable processes only", "{power}, solo legibles";
    quit_abandoned_label(count) = "Quit Abandoned ({count})", "Salir de los abandonados ({count})";
    /// Why a process is marked as abandoned; also its tooltip.
    abandoned_reason(app, age) =
        "Started by {app}, which has quit; nothing is connected to its input or output; running for {age}",
        "Iniciado por {app}, que ya se ha cerrado; no hay nada conectado a su entrada ni a su salida; en ejecución desde hace {age}";
    quit_process_question(name, pid) = "Quit “{name}” (PID {pid})?", "¿Quieres salir de “{name}” (PID {pid})?";
    stop_container_question(name) = "Stop the container “{name}”?", "¿Quieres detener el contenedor “{name}”?";
    app_keeps_running(app) = "“{app}” itself keeps running.", "“{app}” sigue en ejecución.";

    signed_team(kind, team) = "{kind} (Team {team})", "{kind} (equipo {team})";
    signed_by(kind, name, team) = "{kind}: {name} (Team {team})", "{kind}: {name} (equipo {team})";

    days(days, hours, minutes) = "{days}d {hours}h {minutes}m", "{days} d {hours} h {minutes} min";
    hours(hours, minutes, seconds) = "{hours}h {minutes}m {seconds}s", "{hours} h {minutes} min {seconds} s";
    minutes(minutes, seconds) = "{minutes}m {seconds}s", "{minutes} min {seconds} s";
    seconds(seconds) = "{seconds}s", "{seconds} s";

    reopen_app_question(name) = "Quit “{name}” and open it again?", "¿Quieres salir de “{name}” y volver a abrir la app?";
    app_came_back(name) = "“{name}” is open again", "“{name}” se ha vuelto a abrir";
    reopen_app_info(seconds) =
        "monirust asks the app to quit as it normally would, so it can ask you about unsaved changes, and opens it again once it has quit. If it is still running after {seconds} seconds, monirust stops waiting and does not open it again. Keep monirust open until then.",
        "monirust pide a la app que se cierre de la forma habitual, para que pueda preguntarte por los cambios sin guardar, y vuelve a abrirla cuando se haya cerrado. Si pasados {seconds} segundos sigue en ejecución, monirust deja de esperar y no vuelve a abrirla. No cierres monirust hasta entonces.";
    app_not_reopened(name) = "“{name}” was not reopened", "No se ha vuelto a abrir “{name}”";
    app_still_running(seconds) =
        "The app has not quit after {seconds} seconds; it may be waiting for you to answer a question. If it quits later, monirust will not open it again.",
        "La app no se ha cerrado después de {seconds} segundos; puede que esté esperando a que respondas a una pregunta. Si se cierra más tarde, monirust no volverá a abrirla.";
    app_quit_late(seconds) =
        "The app has quit, but it took more than {seconds} seconds and monirust no longer opens it by itself.",
        "La app se ha cerrado, pero ha tardado más de {seconds} segundos y monirust ya no la abre por su cuenta.";
    app_not_opened(error) = "The app has quit, but macOS could not open it again: {error}",
        "La app se ha cerrado, pero macOS no ha podido volver a abrirla: {error}";
    /// `language` is one of the names in the Language menu.
    reopen_question(language) = "Reopen monirust to change the language to “{language}”?",
        "¿Quieres volver a abrir monirust para cambiar el idioma a “{language}”?";
    language_chosen(language) = "Language changed to “{language}”", "Idioma cambiado a “{language}”";

    update_available(version) = "Update Available: monirust {version}", "Actualización disponible: monirust {version}";
    version_available(version) = "monirust {version} is available", "monirust {version} está disponible";
    latest_version(version) = "monirust {version} is the latest version.", "monirust {version} es la última versión.";
    updating_to(version) = "Updating monirust to {version}", "Actualizando monirust a la versión {version}";
    untouched(message) = "{message}\n\nThe installed copy of monirust was left untouched.",
        "{message}\n\nLa copia instalada de monirust no se ha modificado.";
    request_failed(detail) = "The request to GitHub failed: {detail}", "La solicitud a GitHub ha fallado: {detail}";
    request_refused(status) =
        "GitHub refused the request (HTTP {status}), most likely because its limit on requests without an account was reached. Try again later.",
        "GitHub ha rechazado la solicitud (HTTP {status}), probablemente porque se ha alcanzado su límite de solicitudes sin cuenta. Vuelve a intentarlo más tarde.";
    http_status(status) = "GitHub answered with HTTP {status}.", "GitHub ha respondido con HTTP {status}.";
    request_unprepared(error) = "The request could not be prepared: {error}", "No se ha podido preparar la solicitud: {error}";
    tool_not_started(tool, error) = "{tool} could not start: {error}", "No se ha podido iniciar {tool}: {error}";
    tool_exited(tool, status) = "{tool} exited with status {status}", "{tool} ha terminado con el estado {status}";
    checksum_not_downloaded(error) = "The SHA-256 checksum could not be downloaded. {error}",
        "No se ha podido descargar la suma de comprobación SHA-256. {error}";
    not_downloaded(error) = "The update could not be downloaded. {error}", "No se ha podido descargar la actualización. {error}";
    not_saved(error) = "The downloaded update could not be saved: {error}",
        "No se ha podido guardar la actualización descargada: {error}";
    no_staging(error) = "Could not prepare a temporary folder for the update: {error}",
        "No se ha podido preparar una carpeta temporal para la actualización: {error}";
    not_unpacked(detail) = "The download could not be unpacked: {detail}", "No se ha podido descomprimir la descarga: {detail}";
    not_prepared(detail) = "The update could not be prepared: {detail}", "No se ha podido preparar la actualización: {detail}";
    not_replaced(path, error) = "Could not replace {path}: {error}", "No se ha podido reemplazar {path}: {error}";
    not_moved(path, error) = "Could not move the new app into {path}: {error}", "No se ha podido mover la nueva app a {path}: {error}";
    reopen_restored(error) =
        "The updated app could not be reopened: {error}. The previous version was restored and is still running.",
        "No se ha podido volver a abrir la app actualizada: {error}. Se ha restaurado la versión anterior, que sigue en ejecución.";
    reopen_installed(error) =
        "The updated app could not be reopened: {error}. The new version is installed; quit and reopen monirust.",
        "No se ha podido volver a abrir la app actualizada: {error}. La nueva versión está instalada; sal de monirust y vuelve a abrirlo.";
}

plurals! {
    quit_group_question(count, name) {
        one: "Quit “{name}” and its {count} process?", "¿Quieres salir de “{name}” y de su único proceso?";
        other: "Quit “{name}” and its {count} processes?", "¿Quieres salir de “{name}” y de sus {count} procesos?";
    }
    stop_containers_question(count, name) {
        one: "Stop the only container of “{name}”?", "¿Quieres detener el único contenedor de “{name}”?";
        other: "Stop the {count} containers of “{name}”?", "¿Quieres detener los {count} contenedores de “{name}”?";
    }
    containers_stopped(count) {
        one: "The container has stopped", "El contenedor se ha detenido";
        other: "The {count} containers have stopped", "Los {count} contenedores se han detenido";
    }
    others_keep_running(count) {
        one: "{count} of them belongs to another user and will keep running.",
            "{count} de ellos pertenece a otro usuario y seguirá en ejecución.";
        other: "{count} of them belong to another user and will keep running.",
            "{count} de ellos pertenecen a otro usuario y seguirán en ejecución.";
    }
    hidden_too(count, option) {
        one: "{count} of them is hidden by {option}.", "{count} de ellos está oculto por “{option}”.";
        other: "{count} of them are hidden by {option}.", "{count} de ellos están ocultos por “{option}”.";
    }
    only_this_process(count) {
        one: "Only this process is quit, not the {count} process it started.",
            "Solo se sale de este proceso, no del que ha iniciado.";
        other: "Only this process is quit, not the {count} processes it started.",
            "Solo se sale de este proceso, no de los {count} que ha iniciado.";
    }
    not_allowed(count) {
        one: "{count} process could not be quit because it belongs to another user or to the system. Quitting it needs administrator rights, which monirust does not ask for.",
            "No se ha podido salir de {count} proceso porque pertenece a otro usuario o al sistema. Para salir de él se necesitan derechos de administrador, que monirust no solicita.";
        other: "{count} processes could not be quit because they belong to another user or to the system. Quitting them needs administrator rights, which monirust does not ask for.",
            "No se ha podido salir de {count} procesos porque pertenecen a otro usuario o al sistema. Para salir de ellos se necesitan derechos de administrador, que monirust no solicita.";
    }
    quit_abandoned_question(count) {
        one: "Quit {count} abandoned process?", "¿Quieres salir de {count} proceso abandonado?";
        other: "Quit {count} abandoned processes?", "¿Quieres salir de {count} procesos abandonados?";
    }
    quit_abandoned_tooltip(count) {
        one: "Quit {count} abandoned process…", "Salir de {count} proceso abandonado…";
        other: "Quit {count} abandoned processes…", "Salir de {count} procesos abandonados…";
    }
    /// Of `members` processes, always more than one or all of them.
    figures_left_out(count, members) {
        one: "{count} of {members} processes belong to another user; their figures need administrator rights and are left out.",
            "{count} de {members} procesos pertenece a otro usuario; sus datos necesitan derechos de administrador y no se incluyen.";
        other: "{count} of {members} processes belong to another user; their figures need administrator rights and are left out.",
            "{count} de {members} procesos pertenecen a otro usuario; sus datos necesitan derechos de administrador y no se incluyen.";
    }

    // Joined with commas into one sentence by `abandoned::outcome_text`.
    outcome_quit(count) {
        one: "{count} process quit", "Se ha salido de {count} proceso";
        other: "{count} processes quit", "Se ha salido de {count} procesos";
    }
    outcome_gone(count) {
        one: "{count} was already gone", "{count} ya había terminado";
        other: "{count} were already gone", "{count} ya habían terminado";
    }
    outcome_skipped(count) {
        one: "{count} was skipped", "{count} se ha omitido";
        other: "{count} were skipped", "{count} se han omitido";
    }
    /// A count that leaves `count` hidden members out.
    hidden_by(count, visible, option) {
        one: "{visible} ({count} hidden by {option})", "{visible} ({count} oculto por “{option}”)";
        other: "{visible} ({count} hidden by {option})", "{visible} ({count} ocultos por “{option}”)";
    }
    outcome_failed(count) {
        one: "{count} process could not be stopped.", "No se ha podido detener {count} proceso.";
        other: "{count} processes could not be stopped.", "No se han podido detener {count} procesos.";
    }
}

#[cfg(test)]
struct Entry {
    name: &'static str,
    args: &'static [&'static str],
    en: &'static str,
    es: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::with;

    /// Texts that are the same word in both languages.
    const SAME: [&str; 8] = [
        "ZOOM",
        "CPU",
        "CPU_PERCENT",
        "PID",
        "NO",
        "APPS_LABEL",
        "APP",
        "AD_HOC",
    ];

    fn entries() -> impl Iterator<Item = &'static Entry> {
        [TEXTS, MESSAGES, PLURALS_ONE, PLURALS_OTHER]
            .into_iter()
            .flatten()
    }

    /// The `{name}` placeholders of `text`, sorted, repeated ones included.
    fn placeholders(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = text
            .split('{')
            .skip(1)
            .map(|rest| rest.split('}').next().unwrap())
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn every_text_is_translated() {
        for entry in entries() {
            assert!(!entry.en.trim().is_empty(), "{}: no English", entry.name);
            assert!(!entry.es.trim().is_empty(), "{}: no Spanish", entry.name);
            assert_eq!(
                entry.en == entry.es,
                SAME.contains(&entry.name),
                "{}: is it translated?",
                entry.name
            );
        }
    }

    #[test]
    fn placeholders_match_the_arguments_in_both_languages() {
        for entry in [TEXTS, MESSAGES, PLURALS_OTHER].into_iter().flatten() {
            let mut args = entry.args.to_vec();
            args.sort_unstable();
            assert_eq!(placeholders(entry.en), args, "{} in English", entry.name);
            assert_eq!(placeholders(entry.es), args, "{} in Spanish", entry.name);
        }
        for entry in PLURALS_ONE {
            for text in [entry.en, entry.es] {
                let mut found = placeholders(text);
                // "its only process" says the count without a figure.
                if !found.contains(&entry.args[0]) {
                    found.push(entry.args[0]);
                }
                found.sort_unstable();
                let mut args = entry.args.to_vec();
                args.sort_unstable();
                assert_eq!(found, args, "{} for one", entry.name);
            }
        }
    }

    #[test]
    fn both_languages_have_the_same_lines_and_ending() {
        for entry in entries() {
            let lines = |text: &str| text.matches('\n').count();
            assert_eq!(lines(entry.en), lines(entry.es), "{}", entry.name);
            for end in ['…', ':', '?'] {
                assert_eq!(
                    entry.en.ends_with(end),
                    entry.es.ends_with(end),
                    "{}",
                    entry.name
                );
            }
            assert_eq!(
                entry.es.contains('?'),
                entry.es.contains('¿'),
                "{}",
                entry.name
            );
        }
    }

    /// No test can judge a translation, but these must never be swapped.
    #[test]
    fn the_buttons_that_quit_say_what_they_do() {
        assert_eq!(QUIT.es, "Salir");
        assert_eq!(FORCE_QUIT.es, "Forzar salida");
        assert_eq!(CANCEL.es, "Cancelar");
    }

    #[test]
    fn plurals_follow_the_count() {
        assert_eq!(
            quit_group_question(1, "Safari"),
            "Quit “Safari” and its 1 process?"
        );
        assert_eq!(
            quit_group_question(12, "Safari"),
            "Quit “Safari” and its 12 processes?"
        );
        with(Lang::Es, || {
            assert_eq!(
                quit_group_question(1, "Safari"),
                "¿Quieres salir de “Safari” y de su único proceso?"
            );
            assert_eq!(
                quit_group_question(12, "Safari"),
                "¿Quieres salir de “Safari” y de sus 12 procesos?"
            );
            assert_eq!(
                quit_abandoned_question(0),
                "¿Quieres salir de 0 procesos abandonados?"
            );
        });
    }
}
