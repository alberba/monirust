//! What each known macOS process does, by area.
//!
//! One entry per executable name: the sentence in English and Spanish, and
//! where it was read. Nothing here is a guess: a process nobody documents is
//! left out. A source is a page of the system manual, `name(section)`, or
//! the address of a public page. To add one, read its source first, say it in
//! our own words in one short sentence a person who is not technical
//! understands, and give no advice.

use super::{Area, Known};
use crate::lang::Text;

macro_rules! known {
    ($($area:ident {$($name:literal => $en:literal, $es:literal, $source:literal;)*})*) => {
        pub(super) static KNOWN: &[Known] = &[$($(Known {
            name: $name,
            area: Area::$area,
            text: Text { en: $en, es: $es },
            source: $source,
        },)*)*];
    };
}

known! {
    Spotlight {
        "mds" => "Runs the Spotlight index, which searches on this Mac rely on.",
            "Gestiona el índice de Spotlight, en el que se basan las búsquedas en este Mac.",
            "mds(8)";
        "mds_stores" => "Adds the text found in files to the Spotlight index of each disk.",
            "Añade al índice de Spotlight de cada disco el texto que se encuentra en los archivos.",
            "https://eclecticlight.co/2026/02/10/in-the-background-spotlight-indexing/";
        "mdworker" => "Reads new and changed files so that Spotlight can find them.",
            "Lee los archivos nuevos o modificados para que Spotlight pueda encontrarlos.",
            "mdworker(8)";
        "mdworker_shared" => "Reads new and changed files so that Spotlight can find them.",
            "Lee los archivos nuevos o modificados para que Spotlight pueda encontrarlos.",
            "https://eclecticlight.co/2026/10/20/how-spotlight-indexes-in-golden-gate/";
        "corespotlightd" => "Handles searches inside apps, such as those in Notes.",
            "Se ocupa de las búsquedas dentro de las apps, como las de Notas.",
            "https://eclecticlight.co/2026/07/08/core-spotlight-in-action-notes-and-contacts/";
        "filederivatived" => "Extracts text from your files for searches and intelligence features.",
            "Extrae texto de tus archivos para las búsquedas y las funciones inteligentes.",
            "filederivatived(8)";
        "hybridsearchd" => "Powers searches that are carried out on this Mac.",
            "Hace posibles las búsquedas que se realizan en este Mac.",
            "hybridsearchd(8)";
        "parsecd" => "Gets suggestions for Siri, Spotlight, Safari and Look Up.",
            "Obtiene sugerencias para Siri, Spotlight, Safari y Consultar.",
            "parsecd(8)";
        "mdbulkimport" => "Runs the extensions that let Spotlight search more kinds of files.",
            "Ejecuta las extensiones con las que Spotlight busca en más tipos de archivo.",
            "https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
        "mdwrite" => "Helps maintain the Spotlight index.",
            "Ayuda a mantener el índice de Spotlight.",
            "https://eclecticlight.co/2024/11/17/last-week-on-my-mac-health-efficiency/";
        "spotlightknowledged.updater" => "Updates the knowledge that Spotlight uses to improve searches.",
            "Actualiza los conocimientos que usa Spotlight para mejorar las búsquedas.",
            "https://plumby.app/processes/spotlightknowledged";
    }
    Siri {
        "assistantd" => "Makes the features of Siri work.",
            "Se ocupa de las funciones de Siri.",
            "assistantd(8)";
        "assistant_cdmd" => "Works out the meaning of what you ask Siri.",
            "Interpreta lo que le pides a Siri.",
            "assistant_cdmd(1)";
        "siriactionsd" => "Runs and syncs the shortcuts you create in Shortcuts.",
            "Ejecuta y sincroniza los atajos que creas en Atajos.",
            "siriactionsd(1)";
        "proactived" => "Provides suggestions for the Shortcuts app.",
            "Ofrece sugerencias para la app Atajos.",
            "proactived(8)";
        "linkd" => "Lets Siri and Shortcuts carry out actions in apps.",
            "Permite que Siri y Atajos realicen acciones en las apps.",
            "linkd(1)";
        "toolkitd" => "Keeps a list of the actions that apps offer to Siri and Shortcuts.",
            "Mantiene una lista de las acciones que las apps ofrecen a Siri y Atajos.",
            "toolkitd(1)";
        "suggestd" => "Finds contacts and events in Mail, Messages and other apps to suggest them.",
            "Busca contactos y eventos en Mail, Mensajes y otras apps para sugerirlos.",
            "suggestd(8)";
        "reversetemplated" => "Helps find events in your content so that apps can suggest them.",
            "Ayuda a encontrar eventos en tu contenido para que las apps puedan sugerirlos.",
            "reversetemplated(8)";
        "duetexpertd" => "Adapts parts of macOS to the way you use your Mac.",
            "Adapta partes de macOS a tu forma de usar el Mac.",
            "duetexpertd(8)";
        "generativeexperiencesd" => "Creates summaries and text on this Mac.",
            "Crea resúmenes y textos en este Mac.",
            "generativeexperiencesd(8)";
        "textcomposerd" => "Helps compose text on this Mac.",
            "Ayuda a redactar textos en este Mac.",
            "textcomposerd(8)";
        "imageplaygroundd" => "Creates images in the background for Image Playground.",
            "Crea imágenes en segundo plano para Image Playground.",
            "imageplaygroundd(8)";
        "visualintelligenced" => "Runs the features of Visual Intelligence.",
            "Se ocupa de las funciones de Inteligencia visual.",
            "visualintelligenced(8)";
        "intelligenceflowd" => "Connects apps with the intelligence services of macOS.",
            "Conecta las apps con los servicios inteligentes de macOS.",
            "intelligenceflowd(8)";
        "intelligenceplatformd" => "Studies the content on this Mac to learn how the things in it are related.",
            "Analiza el contenido de este Mac para saber qué relación hay entre sus elementos.",
            "intelligenceplatformd(8)";
        "knowledgeconstructiond" => "Analyzes the content on this Mac to learn about you and your device.",
            "Analiza el contenido de este Mac para conocerte a ti y a tu dispositivo.",
            "knowledgeconstructiond(8)";
        "intelligencecontextd" => "Gathers details about you and your devices for intelligence features.",
            "Reúne datos sobre ti y tus dispositivos para las funciones inteligentes.",
            "intelligencecontextd(8)";
        "intelligencetasksd" => "Maintains the data that Apple Intelligence uses.",
            "Mantiene los datos que usa Apple Intelligence.",
            "intelligencetasksd(8)";
        "modelmanagerd" => "Loads and runs machine learning models for macOS.",
            "Carga y ejecuta modelos de aprendizaje automático para macOS.",
            "modelmanagerd(8)";
        "modelcatalogd" => "Stores the machine learning models that macOS uses.",
            "Guarda los modelos de aprendizaje automático que usa macOS.",
            "modelcatalogd(8)";
        "ModelCatalogAgent" => "Stores the machine learning models that macOS uses.",
            "Guarda los modelos de aprendizaje automático que usa macOS.",
            "ModelCatalogAgent(8)";
        "privatecloudcomputed" => "Encrypts requests and sends them to Private Cloud Compute.",
            "Cifra solicitudes y las envía a Private Cloud Compute.",
            "privatecloudcomputed(8)";
        "swtransparencyd" => "Checks the software that Apple Intelligence relies on.",
            "Verifica el software en el que se apoya Apple Intelligence.",
            "swtransparencyd(8)";
        "aned" => "Lets apps run machine learning models on the Neural Engine.",
            "Permite que las apps ejecuten modelos de aprendizaje automático en el Neural Engine.",
            "https://ane-guide.readthedocs.io/en/latest/part-2-reaching/05-software-stack.html";
        "translationd" => "Makes the Translation features work.",
            "Se ocupa de las funciones de traducción.",
            "translationd(8)";
        "Siri" => "Lets you ask Siri to get things done on this Mac.",
            "Te permite pedirle a Siri que haga cosas en este Mac.",
            "https://support.apple.com/guide/mac-help/mchl6b029310/mac";
        "ShortcutsViewService" => "Belongs to Shortcuts, which automates tasks in your apps.",
            "Forma parte de Atajos, que automatiza tareas en tus apps.",
            "https://support.apple.com/guide/shortcuts-mac/apdf22b0444c/mac";
        "corespeechd" => "Helps recognize your voice when you call Siri.",
            "Ayuda a reconocer tu voz cuando llamas a Siri.",
            "https://github.com/fastrepl/anarlog/pull/8811, https://bytetally.app/en/process/corespeechd/";
        "corespeechd_system" => "Helps recognize your voice when you call Siri.",
            "Ayuda a reconocer tu voz cuando llamas a Siri.",
            "https://github.com/fastrepl/anarlog/pull/8811, https://bytetally.app/en/process/corespeechd/";
        "siriknowledged" => "Stores information that Siri uses for your requests.",
            "Guarda información que Siri usa para atender tus peticiones.",
            "https://bytetally.app/en/process/siriknowledged/, https://usekudu.com/programs/siriknowledged";
        "naturallanguaged" => "Checks the text you write when an app asks for it.",
            "Revisa el texto que escribes cuando una app lo pide.",
            "naturallanguaged(8)";
    }
    Photos {
        "photoanalysisd" => "Analyzes your photos to recognize people and objects and to create Memories.",
            "Analiza tus fotos para reconocer personas y objetos y para crear recuerdos.",
            "photoanalysisd(8)";
        "photolibraryd" => "Gives apps access to your photo library.",
            "Da a las apps acceso a tu fototeca.",
            "photolibraryd(8)";
        "mediaanalysisd" => "Analyzes images, for example to recognize the text in them.",
            "Analiza imágenes, por ejemplo para reconocer el texto que contienen.",
            "https://eclecticlight.co/2025/08/12/how-do-live-text-and-visual-look-up-work-now/";
        "cloudphotod" => "Keeps your photos in sync with iCloud Photos.",
            "Mantiene tus fotos sincronizadas con Fotos en iCloud.",
            "cloudphotod(8)";
        "mstreamd" => "Looks after shared albums in Photos.",
            "Se ocupa de los álbumes compartidos de Fotos.",
            "mstreamd(8)";
        "icdd" => "Recognizes cameras and other devices that contain images.",
            "Reconoce las cámaras y otros dispositivos que contienen imágenes.",
            "icdd(8)";
        "ptpcamerad" => "Communicates with connected digital cameras.",
            "Se comunica con las cámaras digitales conectadas.",
            "ptpcamerad(8)";
        "com.apple.cmio.registerassistantservice" => "Registers the plug-ins that let apps capture video and sound.",
            "Registra los módulos que permiten a las apps capturar vídeo y sonido.",
            "com.apple.cmio.registerassistantservice(8)";
        "replayd" => "Lets apps record or broadcast the screen.",
            "Permite que las apps graben o emitan la pantalla.",
            "replayd(8)";
        "coreaudiod" => "Runs Core Audio, which apps use to play and record sound.",
            "Hace funcionar Core Audio, que las apps usan para reproducir y grabar sonido.",
            "coreaudiod(8), https://developer.apple.com/library/archive/documentation/MusicAudio/Conceptual/CoreAudioOverview/WhatisCoreAudio/WhatisCoreAudio.html";
        "audiomxd" => "Coordinates where sound plays between this Mac and nearby Apple devices.",
            "Coordina por dónde sale el sonido entre este Mac y los dispositivos Apple cercanos.",
            "audiomxd(1)";
        "usbaudiod" => "Makes USB audio devices work.",
            "Hace funcionar los dispositivos de audio USB.",
            "usbaudiod(8)";
        "MIDIServer" => "Connects musical instruments and other MIDI devices with apps.",
            "Conecta instrumentos musicales y otros dispositivos MIDI con las apps.",
            "MIDIServer(8)";
        "rcd" => "Sends the play and pause keys and remote controls to the right app.",
            "Hace llegar las teclas de reproducción y los mandos a distancia a la app adecuada.",
            "rcd(8)";
        "shazamd" => "Runs the services of Shazam.",
            "Hace funcionar los servicios de Shazam.",
            "shazamd(8)";
        "AMPLibraryAgent" => "Manages the library of the Music and TV apps.",
            "Gestiona la biblioteca de las apps Música y TV.",
            "AMPLibraryAgent(8)";
        "AMPArtworkAgent" => "Manages the artwork of your music and video library.",
            "Gestiona las ilustraciones de tu biblioteca de música y vídeo.",
            "AMPArtworkAgent(8)";
        "mediasharingd" => "Shares your media library with other devices.",
            "Comparte tu biblioteca multimedia con otros dispositivos.",
            "mediasharingd(8)";
        "watchlistd" => "Supports the Apple TV app.",
            "Da servicio a la app Apple TV.",
            "watchlistd(8)";
        "SpeechSynthesisServer" => "Speaks selected text and announces the time.",
            "Lee en voz alta el texto seleccionado y anuncia la hora.",
            "SpeechSynthesisServer(8)";
        "com.apple.speech.speechsynthesisd" => "Turns text into speech for Siri, VoiceOver and other features.",
            "Convierte texto en voz para Siri, VoiceOver y otras funciones.",
            "com.apple.speech.speechsynthesisd(8)";
        "VTDecoderXPCService" => "Decodes video for apps.",
            "Descodifica vídeo para las apps.",
            "https://tendmac.app/guides/what-is-vtdecoderxpcservice, https://developer.apple.com/documentation/videotoolbox";
        "localspeechrecognition" => "Recognizes the words spoken in audio.",
            "Reconoce las palabras que se dicen en un audio.",
            "https://developer.apple.com/documentation/speech";
        "VDCAssistant" => "Lets several apps use the same camera at once.",
            "Permite que varias apps usen la misma cámara a la vez.",
            "VDCAssistant(8)";
        "UVCAssistant" => "Handles the video of USB cameras that follow the webcam standard.",
            "Se ocupa del vídeo de las cámaras USB que siguen el estándar de las cámaras web.",
            "https://trythrum.app/processes/uvcassistant/, https://github.com/showmewebcam/showmewebcam/issues/164";
        "AudioComponentRegistrar" => "Manages the audio plug-ins that music and sound apps use.",
            "Gestiona los módulos de audio que usan las apps de música y sonido.",
            "https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/, https://ramkeeper.com/processes";
        "mediaremoted" => "Runs the controls for what is playing on this Mac.",
            "Hace funcionar los controles de lo que se está reproduciendo en este Mac.",
            "https://ramkeeper.com/processes, https://docs.rs/crate/media-remote/0.3.7/source/README.md";
        "AirPlayXPCHelper" => "Controls which programs can find AirPlay devices and send sound to them.",
            "Controla qué programas pueden encontrar dispositivos AirPlay y enviarles sonido.",
            "https://github.com/Optimus-Player/AirPlay-Enabler";
        "fairplayd" => "Decrypts content protected with FairPlay, the copy protection of Apple.",
            "Descifra contenidos protegidos con FairPlay, el sistema anticopia de Apple.",
            "https://nicolo.dev/en/blog/fairplay-apple-obfuscation/";
        "amsondevicestoraged" => "Stores data on this Mac for Apple media services.",
            "Guarda en este Mac datos de los servicios multimedia de Apple.",
            "https://bytetally.app/en/process/amsondevicestoraged/";
    }
    ICloud {
        "cloudd" => "Syncs the data that macOS and apps keep in iCloud.",
            "Sincroniza los datos que macOS y las apps guardan en iCloud.",
            "cloudd(8), https://developer.apple.com/documentation/cloudkit";
        "bird" => "Keeps the documents you store in iCloud up to date.",
            "Mantiene al día los documentos que guardas en iCloud.",
            "bird(8)";
        "syncdefaultsd" => "Shares small pieces of data, such as app settings, between your devices through iCloud.",
            "Comparte pequeños datos, como ajustes de las apps, entre tus dispositivos a través de iCloud.",
            "syncdefaultsd(8), https://developer.apple.com/documentation/foundation/nsubiquitouskeyvaluestore";
        "coredatad" => "Syncs the data of apps that store it in iCloud.",
            "Sincroniza los datos de las apps que los guardan en iCloud.",
            "coredatad(8)";
        "cksharingmanagementd" => "Manages who takes part in items shared through iCloud.",
            "Gestiona quién participa en los elementos compartidos por iCloud.",
            "cksharingmanagementd(8)";
        "icloudwebd" => "Supports the features of iCloud on the web.",
            "Da servicio a las funciones de iCloud en la web.",
            "icloudwebd(8)";
        "biomesyncd" => "Syncs data between the devices of your account.",
            "Sincroniza datos entre los dispositivos de tu cuenta.",
            "biomesyncd(8)";
        "Keychain Circle Notification" => "Takes part in syncing iCloud Keychain.",
            "Participa en la sincronización del llavero de iCloud.",
            "Keychain Circle Notification(8)";
        "appleaccounttransparencyd" => "Keeps a record of events of your Apple Account.",
            "Guarda un registro de eventos de tu cuenta de Apple.",
            "appleaccounttransparencyd(8)";
        "accountsd" => "Keeps the accounts that macOS shares with apps.",
            "Guarda las cuentas que macOS comparte con las apps.",
            "https://developer.apple.com/documentation/accounts";
        "ProtectedCloudKeySyncing" => "Backs up and syncs encryption keys with iCloud.",
            "Guarda una copia de las claves de cifrado en iCloud y las sincroniza.",
            "ProtectedCloudKeySyncing(8)";
        "FeatureAccessAgent" => "Keeps track of your iCloud subscription.",
            "Lleva el control de tu suscripción a iCloud.",
            "FeatureAccessAgent(8)";
        "akd" => "Checks your identity when you sign in with your Apple Account.",
            "Comprueba tu identidad cuando inicias sesión con tu cuenta de Apple.",
            "https://osxdaily.com/2023/10/14/what-is-akauthorizationremoteview-and-akd-process-on-mac/, https://bytetally.app/en/process/akd/";
        "amsaccountsd" => "Manages the account you use in the App Store, Music and TV.",
            "Gestiona la cuenta que usas en App Store, Música y TV.",
            "https://bytetally.app/en/process/amsaccountsd/";
        "familycircled" => "Keeps the details of your Family Sharing group up to date.",
            "Mantiene al día los datos de tu grupo de En Familia.",
            "https://bytetally.app/en/process/familycircled/, https://siftmac.com/process/familycircled";
    }
    People {
        "contactsd" => "Manages your contacts and gives apps access to them.",
            "Gestiona tus contactos y da a las apps acceso a ellos.",
            "contactsd(8)";
        "contactsdonationagent" => "Remembers recent addresses, phone numbers and places so you can use them again.",
            "Recuerda direcciones, teléfonos y lugares recientes para que puedas volver a usarlos.",
            "contactsdonationagent(8)";
        "recentsd" => "Remembers recent addresses, phone numbers and places so you can use them again.",
            "Recuerda direcciones, teléfonos y lugares recientes para que puedas volver a usarlos.",
            "recentsd(8)";
        "postersyncd" => "Syncs the posters of your contacts.",
            "Sincroniza los pósteres de tus contactos.",
            "postersyncd(8)";
        "UserPictureSyncAgent" => "Keeps your user picture the same as the one on your contact card.",
            "Mantiene tu foto de usuario igual que la de tu tarjeta de contacto.",
            "UserPictureSyncAgent(8)";
        "callservicesd" => "Keeps track of calls while they are in progress.",
            "Lleva el control de las llamadas en curso.",
            "callservicesd(8)";
        "callintelligenced" => "Runs the intelligence features for calls.",
            "Se ocupa de las funciones inteligentes de las llamadas.",
            "callintelligenced(8)";
        "CommCenter" => "Lets the Mac make and receive phone calls.",
            "Permite hacer y recibir llamadas telefónicas en el Mac.",
            "CommCenter(8)";
        "calaccessd" => "Gives apps access to your calendars and shows their notifications.",
            "Da a las apps acceso a tus calendarios y muestra sus notificaciones.",
            "calaccessd(8)";
        "dataaccessd" => "Syncs your calendars with calendar servers.",
            "Sincroniza tus calendarios con los servidores de calendario.",
            "dataaccessd(8)";
        "navd" => "Works out when you need to leave to arrive on time for an event.",
            "Calcula cuándo tienes que salir para llegar a tiempo a un evento.",
            "navd(8)";
        "mobiletimerd" => "Manages alarms and timers and tells you when they go off.",
            "Gestiona las alarmas y los temporizadores y te avisa cuando suenan.",
            "mobiletimerd(8)";
        "transparencyd" => "Checks the security keys that Messages uses.",
            "Verifica las claves de seguridad que usa Mensajes.",
            "transparencyd(8)";
        "stickersd" => "Manages the stickers you create and use.",
            "Gestiona los stickers que creas y usas.",
            "stickersd(8)";
        "imagent" => "Receives iMessage messages and FaceTime calls, even when those apps are closed.",
            "Recibe los mensajes de iMessage y las llamadas de FaceTime, aunque sus apps estén cerradas.",
            "https://mackeeper.com/blog/what-is-imagent-on-mac, https://iboysoft.com/wiki/imagent-process-mac.html";
        "identityservicesd" => "Registers this Mac with iMessage and FaceTime so that others can reach you.",
            "Registra este Mac en iMessage y FaceTime para que puedan contactar contigo.",
            "https://bytetally.app/en/process/identityservicesd/, https://macsecurity.net/view/662-identityservicesd-high-cpu-mac";
        "avconferenced" => "Handles the sound and video of FaceTime calls.",
            "Se ocupa del sonido y el vídeo de las llamadas de FaceTime.",
            "https://eclecticlight.co/2021/11/22/more-memory-leaks-in-monterey-12-0-1-how-to-avoid-them/, https://cleanmymac.com/blog/avconferenced-mac-high-cpu";
        "remindd" => "Syncs your reminders and alerts you when they are due.",
            "Sincroniza tus recordatorios y te avisa cuando llega el momento.",
            "https://blog.mattheworiordan.com/p/i-reverse-engineered-apples-reminders, https://plumby.app/processes/remindd";
        "maild" => "Manages the extensions you add to Mail.",
            "Gestiona las extensiones que añades a Mail.",
            "https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    }
    Network {
        "airportd" => "Manages the Wi-Fi connection.",
            "Gestiona la conexión Wi-Fi.",
            "airportd(8), WiFiAgent(8)";
        "WiFiAgent" => "Carries out Wi-Fi tasks for the user who is logged in.",
            "Realiza tareas de la Wi-Fi para el usuario que ha iniciado sesión.",
            "WiFiAgent(8)";
        "wifip2pd" => "Connects this Mac directly to nearby devices over Wi-Fi.",
            "Conecta este Mac directamente con dispositivos cercanos por Wi-Fi.",
            "wifip2pd(8)";
        "WirelessRadioManagerd" => "Lets the wireless radios of the Mac work side by side.",
            "Permite que las conexiones inalámbricas del Mac funcionen a la vez.",
            "WirelessRadioManagerd(8)";
        "configd" => "Tracks the settings and state of the Mac, such as the network, and tells apps when they change.",
            "Sigue los ajustes y el estado del Mac, como la red, y avisa a las apps cuando cambian.",
            "configd(8)";
        "mDNSResponder" => "Looks up the addresses of websites and finds devices on your network.",
            "Busca las direcciones de los sitios web y encuentra dispositivos en tu red.",
            "mDNSResponder(8)";
        "mDNSResponderHelper" => "Helps mDNSResponder with tasks that need more permissions.",
            "Ayuda a mDNSResponder en las tareas que necesitan más permisos.",
            "mDNSResponderHelper(8)";
        "nsurlsessiond" => "Downloads and uploads data in the background for apps.",
            "Descarga y sube datos en segundo plano para las apps.",
            "nsurlsessiond(8)";
        "networkserviceproxy" => "Connects some Apple services to the internet through a proxy.",
            "Conecta algunos servicios de Apple a internet a través de un proxy.",
            "networkserviceproxy(8)";
        "nesessionmanager" => "Starts and stops VPN connections and network content filters.",
            "Inicia y detiene las conexiones VPN y los filtros de contenido de red.",
            "nesessionmanager(8)";
        "nehelper" => "Applies the settings of VPNs and other network extensions.",
            "Aplica los ajustes de las VPN y de otras extensiones de red.",
            "nehelper(8)";
        "neagent" => "Runs the VPN and content filter extensions of apps.",
            "Ejecuta las extensiones de VPN y de filtro de contenido de las apps.",
            "neagent(8)";
        "CFNetworkAgent" => "Checks whether networks work with the connection methods of macOS.",
            "Comprueba si las redes son compatibles con los métodos de conexión de macOS.",
            "CFNetworkAgent(8)";
        "captiveagent" => "Detects Wi-Fi networks that ask you to log in on a web page.",
            "Detecta las redes Wi-Fi que piden iniciar sesión en una página web.",
            "captiveagent(8)";
        "netbiosd" => "Finds and announces computers on Windows (NetBIOS) networks.",
            "Encuentra y anuncia ordenadores en redes de Windows (NetBIOS).",
            "netbiosd(8)";
        "apsd" => "Receives the push notifications that Apple sends to apps.",
            "Recibe las notificaciones push que Apple envía a las apps.",
            "apsd(8)";
        "InternetSharing" => "Shares the internet connection of this Mac with other devices.",
            "Comparte la conexión a internet de este Mac con otros dispositivos.",
            "InternetSharing(8)";
        "smbd" => "Lets other computers use the folders this Mac shares.",
            "Permite que otros ordenadores usen las carpetas que comparte este Mac.",
            "smbd(8)";
        "screensharingd" => "Lets other people see or control the screen of this Mac when it is shared.",
            "Permite que otras personas vean o controlen la pantalla de este Mac cuando se comparte.",
            "screensharingd(8)";
        "AssetCacheLocatorService" => "Looks for Macs on your network that keep copies of Apple downloads.",
            "Busca en tu red ordenadores Mac que guarden copias de las descargas de Apple.",
            "AssetCacheLocatorService(8)";
        "AssetCache" => "Keeps copies of Apple downloads to share them with devices on your network.",
            "Guarda copias de las descargas de Apple para compartirlas con los dispositivos de tu red.",
            "AssetCache(8)";
        "AssetCacheTetheratorService" => "Helps share the internet connection of this Mac with USB devices.",
            "Ayuda a compartir la conexión a internet de este Mac con dispositivos USB.",
            "AssetCacheTetheratorService(8)";
        "symptomsd" => "Analyzes the quality of the network and how much apps use it.",
            "Analiza la calidad de la red y cuánto la usan las apps.",
            "https://bytetally.app/en/process/symptomsd/, netusage(1)";
        "wifivelocityd" => "Carries out diagnostics of the Wi-Fi connection.",
            "Realiza diagnósticos de la conexión Wi-Fi.",
            "wifivelocityd(8), https://bytetally.app/en/process/wifivelocityd/";
    }
    Security {
        "com.apple.SafariPlatformSupport.Helper" => "Offers to fill in one-time codes in the text fields of apps.",
            "Ofrece rellenar los códigos de un solo uso en los campos de texto de las apps.",
            "https://github.com/your-moon/tern/issues/82, https://github.com/anthropics/claude-code/issues/106108, https://developer.apple.com/documentation/bundleresources/information-property-list/nsautofillrequirestextcontenttypeforonetimecodeonmac";
        "tccd" => "Controls which apps can use private data, the camera or the microphone.",
            "Controla qué apps pueden usar datos privados, la cámara o el micrófono.",
            "https://github.com/yo-yo-yo-jbo/macos_tcc";
        "syspolicyd" => "Decides which software can be installed and opened.",
            "Decide qué software se puede instalar y abrir.",
            "syspolicyd(8)";
        "xprotectd" => "Detects known malicious software and stops it from running.",
            "Detecta software malicioso conocido e impide que se ejecute.",
            "xprotectd(8)";
        "XprotectService" => "Checks apps for known malicious software when they are opened.",
            "Comprueba si las apps que se abren contienen software malicioso conocido.",
            "https://eclecticlight.co/2025/05/04/last-week-on-my-mac-checking-code-can-take-longer-now/";
        "amfid" => "Checks that the programs that run have not been altered.",
            "Comprueba que los programas que se ejecutan no se han alterado.",
            "amfid(8)";
        "trustd" => "Checks whether security certificates, such as those of websites, can be trusted.",
            "Comprueba si los certificados de seguridad, como los de los sitios web, son de confianza.",
            "trustd(8)";
        "swcd" => "Connects apps with their websites so that they can share passwords and links.",
            "Conecta las apps con sus sitios web para que puedan compartir contraseñas y enlaces.",
            "swcd(8), https://developer.apple.com/documentation/xcode/supporting-associated-domains";
        "secd" => "Controls access to the passwords and keys in the keychain.",
            "Controla el acceso a las contraseñas y claves del llavero.",
            "secd(8)";
        "securityd" => "Protects the keychain and carries out encryption for apps.",
            "Protege el llavero y realiza operaciones de cifrado para las apps.",
            "securityd(1)";
        "securityd_system" => "Controls access to the passwords and keys that belong to macOS itself.",
            "Controla el acceso a las contraseñas y claves que son del propio macOS.",
            "securityd_system(8)";
        "SecurityAgent" => "Shows the windows that ask for your password to authorize a change.",
            "Muestra las ventanas que piden tu contraseña para autorizar un cambio.",
            "SecurityAgent(8)";
        "coreauthd" => "Asks for your password or fingerprint when an app needs to confirm that it is you.",
            "Te pide la contraseña o la huella cuando una app necesita confirmar tu identidad.",
            "coreauthd(8)";
        "biometrickitd" => "Supports identification with Touch ID.",
            "Hace posible la identificación con Touch ID.",
            "biometrickitd(8)";
        "opendirectoryd" => "Manages user accounts and checks their passwords.",
            "Gestiona las cuentas de usuario y comprueba sus contraseñas.",
            "opendirectoryd(8)";
        "userauthd" => "Manages the passwords and other ways users prove who they are.",
            "Gestiona las contraseñas y otras formas de identificarse de los usuarios.",
            "userauthd(8)";
        "sandboxd" => "Helps keep apps within the limits of what they are allowed to do.",
            "Ayuda a mantener las apps dentro de lo que tienen permitido hacer.",
            "sandboxd(8)";
        "secinitd" => "Sets the security limits of each program when it starts.",
            "Establece los límites de seguridad de cada programa al iniciarse.",
            "secinitd(8)";
        "ScopedBookmarkAgent" => "Lets apps open again the files and folders you gave them access to.",
            "Permite que las apps vuelvan a abrir los archivos y carpetas a los que les diste acceso.",
            "ScopedBookmarkAgent(8), https://developer.apple.com/documentation/professional-video-applications/enabling-security-scoped-bookmark-and-url-access";
        "containermanagerd" => "Creates and manages the private folder of each app.",
            "Crea y gestiona la carpeta privada de cada app.",
            "containermanagerd(8)";
        "containermanagerd_system" => "Creates and manages the private folders of apps for the system.",
            "Crea y gestiona las carpetas privadas de las apps para el sistema.",
            "containermanagerd_system(8)";
        "taskgated" => "Decides which programs can inspect or control others.",
            "Decide qué programas pueden examinar o controlar otros.",
            "taskgated(8)";
        "socketfilterfw" => "Runs the firewall, which controls incoming connections to apps.",
            "Hace funcionar el firewall, que controla las conexiones entrantes a las apps.",
            "socketfilterfw(8)";
        "endpointsecurityd" => "Supports security apps that watch what happens on the Mac.",
            "Da servicio a las apps de seguridad que vigilan lo que ocurre en el Mac.",
            "endpointsecurityd(8)";
        "ctkd" => "Makes smart cards work with the Mac.",
            "Hace funcionar las tarjetas inteligentes en el Mac.",
            "ctkd(8)";
        "ctkahp" => "Carries out smart card tasks for the user who is logged in.",
            "Realiza tareas con tarjetas inteligentes para el usuario que ha iniciado sesión.",
            "ctkahp(8)";
        "passd" => "Manages Apple Pay and Wallet.",
            "Gestiona Apple Pay y Cartera.",
            "passd(8)";
        "financed" => "Helps manage Apple Pay and Wallet.",
            "Ayuda a gestionar Apple Pay y Cartera.",
            "financed(8)";
        "com.apple.Safari.SafeBrowsing.Service" => "Updates the lists of dangerous websites that Safari warns about.",
            "Actualiza las listas de sitios web peligrosos sobre los que avisa Safari.",
            "com.apple.Safari.SafeBrowsing.Service(8)";
        "webprivacyd" => "Updates the lists used to stop websites from tracking you.",
            "Actualiza las listas que sirven para evitar que los sitios web te rastreen.",
            "webprivacyd(8)";
        "adprivacyd" => "Manages your privacy choices for Apple advertising.",
            "Gestiona tus opciones de privacidad en la publicidad de Apple.",
            "adprivacyd(8)";
        "parentalcontrolsd" => "Applies parental controls to restricted users.",
            "Aplica los controles parentales a los usuarios con restricciones.",
            "parentalcontrolsd(8)";
        "ScreenTimeAgent" => "Supports Screen Time.",
            "Da servicio a Tiempo de uso.",
            "ScreenTimeAgent(8)";
        "UsageTrackingAgent" => "Watches the limits you set in Screen Time.",
            "Vigila los límites que estableces en Tiempo de uso.",
            "UsageTrackingAgent(8)";
        "assessmentagent" => "Supports the apps used to take exams on the Mac.",
            "Da servicio a las apps que se usan para hacer exámenes en el Mac.",
            "assessmentagent(8), https://developer.apple.com/documentation/automaticassessmentconfiguration";
        "dmd" => "Supports the remote management of devices by an organization.",
            "Da servicio a la gestión remota de dispositivos por parte de una organización.",
            "dmd(8), https://developer.apple.com/documentation/devicemanagement";
        "mdmclient" => "Receives the settings an organization sends to the Macs it manages.",
            "Recibe los ajustes que una organización envía a los Mac que gestiona.",
            "mdmclient(1)";
        "ManagedClient" => "Applies the settings an organization sets on the Macs it manages.",
            "Aplica los ajustes que una organización establece en los Mac que gestiona.",
            "ManagedClient(8)";
        "coreautha" => "Shows the windows that ask you to confirm that it is you.",
            "Muestra las ventanas que te piden confirmar que eres tú.",
            "coreautha(8), https://developer.apple.com/documentation/localauthentication";
        "authd" => "Decides whether a program can carry out an action that needs authorization.",
            "Decide si un programa puede realizar una acción que requiere autorización.",
            "https://book.hacktricks.xyz/macos-hardening/macos-security-and-privilege-escalation/macos-security-protections/macos-authorizations-db-and-authd";
        "CoreServicesUIAgent" => "Shows security warnings, such as those about apps you open for the first time.",
            "Muestra avisos de seguridad, como los de las apps que abres por primera vez.",
            "https://macpaw.com/how-to/get-rid-of-core-services-ui-agent, https://www.huntress.com/blog/macos-notifications";
        "com.apple.CodeSigningHelper" => "Reads the information file of an app for programs that cannot open it themselves.",
            "Lee el archivo de información de una app para los programas que no pueden abrirlo.",
            "https://raw.githubusercontent.com/apple-oss-distributions/Security/main/OSX/libsecurity_codesigning/CodeSigningHelper/main.c";
        "mobileactivationd" => "Manages the activation of this Mac and takes part in Activation Lock.",
            "Gestiona la activación de este Mac e interviene en el Bloqueo de activación.",
            "https://bytetally.app/en/process/mobileactivationd/, https://github.com/bridgepatcher/BridgePatcher/issues/602";
        "ciphermld" => "Supports looking up data on servers without revealing what is being looked up.",
            "Permite consultar datos en servidores sin revelar qué se busca.",
            "ciphermld(8), https://machinelearning.apple.com/research/homomorphic-encryption";
        "ManagedSettingsAgent" => "Keeps the restrictions set on this Mac and tells other processes when they change.",
            "Guarda las restricciones fijadas en este Mac y avisa a otros procesos cuando cambian.",
            "ManagedSettingsAgent(8), https://developer.apple.com/documentation/managedsettings";
        "managedappdistributiond" => "Helps install the apps that an organization assigns to the Macs it manages.",
            "Ayuda a instalar las apps que una organización asigna a los Mac que gestiona.",
            "managedappdistributiond(8), https://bytetally.app/en/process/managedappdistributiond/";
        "managedappdistributionagent" => "Helps install the apps that an organization assigns to the Macs it manages.",
            "Ayuda a instalar las apps que una organización asigna a los Mac que gestiona.",
            "managedappdistributionagent(8), https://bytetally.app/en/process/managedappdistributionagent/";
    }
    Desktop {
        "WindowServer" => "Draws the windows of all apps on the screen and passes them what you type and click.",
            "Dibuja en pantalla las ventanas de todas las apps y les envía lo que tecleas y pulsas.",
            "WindowServer(8)";
        "Dock" => "Shows the Dock.",
            "Muestra el Dock.",
            "Dock(8)";
        "ControlCenter" => "Shows Control Center and its controls in the menu bar.",
            "Muestra el centro de control y sus controles en la barra de menús.",
            "ControlCenter(8)";
        "MenuBarAgent" => "Makes the menu bar work.",
            "Hace funcionar la barra de menús.",
            "MenuBarAgent(8)";
        "SystemUIServer" => "Shows status icons at the right of the menu bar.",
            "Muestra iconos de estado a la derecha de la barra de menús.",
            "SystemUIServer(8)";
        "NotificationCenter" => "Shows notifications and Notification Center.",
            "Muestra las notificaciones y el centro de notificaciones.",
            "NotificationCenter(8)";
        "usernoted" => "Delivers the notifications of apps and macOS.",
            "Hace llegar las notificaciones de las apps y de macOS.",
            "usernoted(8)";
        "donotdisturbd" => "Manages Do Not Disturb.",
            "Gestiona No molestar.",
            "donotdisturbd(8)";
        "chronod" => "Keeps widgets up to date.",
            "Mantiene al día los widgets.",
            "https://eclecticlight.co/2025/07/21/what-does-runningboard-do-3-xpc-services-chronod-and-widget-timelines/";
        "loginwindow" => "Shows the login window and sets up your session when you log in.",
            "Muestra la ventana de inicio de sesión y prepara tu sesión cuando entras.",
            "https://eclecticlight.co/2023/03/18/loginwindow-does-more-than-log-you-in/";
        "fontd" => "Makes fonts available to apps.",
            "Pone los tipos de letra a disposición de las apps.",
            "fontd(8)";
        "fontworker" => "Checks and registers the fonts on the Mac.",
            "Comprueba y registra los tipos de letra del Mac.",
            "fontworker(8)";
        "iconservicesagent" => "Creates the icons that macOS shows for apps and files.",
            "Crea los iconos que macOS muestra para las apps y los archivos.",
            "iconservicesagent(1)";
        "iconservicesd" => "Keeps a shared store of icons.",
            "Mantiene un almacén compartido de iconos.",
            "iconservicesd(1)";
        "colorsyncd" => "Helps show accurate colors on screens and other devices.",
            "Ayuda a mostrar colores fieles en pantallas y otros dispositivos.",
            "colorsyncd(8), https://developer.apple.com/documentation/colorsync";
        "corebrightnessd" => "Manages Night Shift, which makes the colors of the screen warmer.",
            "Gestiona Night Shift, que da un tono más cálido a los colores de la pantalla.",
            "corebrightnessd(8)";
        "pboard" => "Keeps what you copy so that you can paste it.",
            "Guarda lo que copias para que puedas pegarlo.",
            "pboard(8)";
        "pbs" => "Fills the Services menu of apps.",
            "Rellena el menú Servicios de las apps.",
            "pbs(8)";
        "imklaunchagent" => "Opens the input method you choose for typing.",
            "Abre el método de entrada que eliges para escribir.",
            "imklaunchagent(8)";
        "universalaccessd" => "Supports the accessibility features.",
            "Da servicio a las funciones de accesibilidad.",
            "universalaccessd(8)";
        "PIPAgent" => "Shows videos in picture in picture.",
            "Muestra vídeos con la función “imagen dentro de imagen”.",
            "PIPAgent(8)";
        "talagentd" => "Helps apps reopen the way you left them.",
            "Ayuda a que las apps se vuelvan a abrir tal como las dejaste.",
            "talagentd(8), talagent(8)";
        "sharedfilelistd" => "Keeps the lists of recent items and of favorites in the Finder.",
            "Mantiene las listas de ítems recientes y de favoritos del Finder.",
            "sharedfilelistd(8)";
        "helpd" => "Manages the help of apps and macOS.",
            "Gestiona la ayuda de las apps y de macOS.",
            "helpd(8)";
        "AXVisualSupportAgent" => "Supports the accessibility features.",
            "Da servicio a las funciones de accesibilidad.",
            "https://developer.apple.com/documentation/accessibility";
        "AccessibilityUIServer" => "Supports the accessibility features.",
            "Da servicio a las funciones de accesibilidad.",
            "https://developer.apple.com/documentation/accessibility";
        "WindowManager" => "Runs Stage Manager and shows the desktop when you click the wallpaper.",
            "Hace funcionar el organizador visual y muestra el escritorio al hacer clic en el fondo.",
            "https://redzumi.dev/macos-windowmanager-focus-flicker/, https://ramkeeper.com/processes";
        "WallpaperAgent" => "Applies the wallpaper and the screen saver you choose.",
            "Aplica el fondo de pantalla y el salvapantallas que eliges.",
            "https://bytetally.app/en/process/wallpaperagent/, https://ramkeeper.com/processes";
        "AppleSpell" => "Checks the spelling of what you write in apps.",
            "Revisa la ortografía de lo que escribes en las apps.",
            "https://www.howtogeek.com/358145/what-is-applespell-and-why-is-it-running-on-my-mac/";
        "TextInputMenuAgent" => "Shows the Input menu, used to change the keyboard language, in the menu bar.",
            "Muestra en la barra de menús el menú Teclado, que sirve para cambiar de idioma al escribir.",
            "https://forum.keyboardmaestro.com/t/show-keyboard-viewer/32242, https://support.apple.com/en-asia/guide/mac-help/aside/glos52ed78a0/12.0/mac";
        "UserNotificationCenter" => "Shows alert windows on behalf of other processes.",
            "Muestra ventanas de alerta en nombre de otros procesos.",
            "https://github.com/standardapplied/sail/pull/669";
        "UIKitSystem" => "Lets apps made for iPhone and iPad work on the Mac.",
            "Permite que las apps creadas para el iPhone y el iPad funcionen en el Mac.",
            "https://eclecticlight.co/2021/04/21/how-macos-manages-ios-apps-runningboard-comes-of-age/";
        "com.apple.quicklook.ThumbnailsAgent" => "Creates the thumbnails that show what files contain.",
            "Crea las miniaturas que muestran el contenido de los archivos.",
            "https://eclecticlight.co/2025/04/16/how-pluginkit-enables-app-extensions/";
        "MTLAssetUpgraderD" => "Prepares the graphics code of apps for the GPU and the macOS version of this Mac.",
            "Prepara el código gráfico de las apps para la GPU y la versión de macOS de este Mac.",
            "MTLAssetUpgraderD(8), https://developer.apple.com/documentation/metal/mtlbinaryarchive";
    }
    Files {
        "com.apple.appkit.xpc.openAndSavePanelService" => "Shows the panels where you choose a file to open or where to save it.",
            "Muestra los paneles donde eliges qué archivo abrir o dónde guardarlo.",
            "https://eclecticlight.co/2026/02/07/explainer-xpc/, https://developer.apple.com/documentation/security/accessing-files-from-the-macos-app-sandbox";
        "apfsd" => "Looks after the disks in Apple's format, including their encryption.",
            "Se ocupa de los discos con el formato de Apple, incluido su cifrado.",
            "apfsd(8)";
        "diskarbitrationd" => "Detects disks when they are connected and makes them available.",
            "Detecta los discos cuando se conectan y los pone a tu disposición.",
            "diskarbitrationd(8)";
        "storagekitd" => "Carries out operations on disks for other parts of macOS.",
            "Realiza operaciones con los discos para otras partes de macOS.",
            "storagekitd(8)";
        "fskitd" => "Lets apps add support for more disk formats.",
            "Permite que las apps añadan compatibilidad con más formatos de disco.",
            "fskitd(8), https://developer.apple.com/documentation/fskit";
        "fseventsd" => "Records changes to files and folders and tells the apps that ask for them.",
            "Registra los cambios en archivos y carpetas y avisa a las apps que lo piden.",
            "https://eclecticlight.co/2017/09/12/watching-macos-file-systems-fsevents-and-volume-journals/, https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/TechnologyOverview/TechnologyOverview.html";
        "fileproviderd" => "Lets apps show files kept in remote storage, such as cloud drives.",
            "Permite que las apps muestren archivos guardados en otro lugar, como los de la nube.",
            "fileproviderd(8), https://developer.apple.com/documentation/fileprovider";
        "filecoordinationd" => "Stops apps from changing the same file at the same time.",
            "Evita que varias apps cambien el mismo archivo a la vez.",
            "filecoordinationd(8)";
        "revisiond" => "Keeps earlier versions of your documents.",
            "Guarda versiones anteriores de tus documentos.",
            "revisiond(8)";
        "backupd" => "Makes the backups of Time Machine.",
            "Hace las copias de seguridad de Time Machine.",
            "backupd(8)";
        "backupd-helper" => "Decides when to start a Time Machine backup.",
            "Decide cuándo iniciar una copia de seguridad de Time Machine.",
            "backupd-helper(8)";
        "deleted" => "Frees up disk space when it is running low.",
            "Libera espacio en el disco cuando queda poco.",
            "deleted(8)";
        "diskimagesiod" => "Reads and writes the disk images you open.",
            "Lee y escribe en las imágenes de disco que abres.",
            "diskimagesiod(8)";
        "autofsd" => "Updates the network folders that connect automatically when the network changes.",
            "Actualiza las carpetas de red que se conectan automáticamente cuando cambia la red.",
            "autofsd(8)";
        "automountd" => "Connects network folders automatically when they are needed.",
            "Conecta automáticamente las carpetas de red cuando hacen falta.",
            "automountd(8)";
        "NetAuthSysAgent" => "Connects to shared folders on the network.",
            "Se conecta a las carpetas compartidas de la red.",
            "NetAuthSysAgent(8)";
        "DiskUnmountWatcher" => "Removes the saved credentials of a disk when it is ejected.",
            "Borra las credenciales guardadas de un disco cuando se expulsa.",
            "DiskUnmountWatcher(8)";
        "deleted_helper" => "Deletes files that can be removed when disk space is needed.",
            "Borra archivos prescindibles cuando hace falta espacio en el disco.",
            "deleted_helper(8)";
    }
    Devices {
        "bluetoothd" => "Manages Bluetooth connections and paired devices.",
            "Gestiona las conexiones Bluetooth y los dispositivos enlazados.",
            "https://www.unix.com/man-page/mojave/8/bluetoothd";
        "BTLEServer" => "Works with low energy Bluetooth devices.",
            "Se ocupa de los dispositivos Bluetooth de bajo consumo.",
            "BTLEServer(1)";
        "sharingd" => "Runs AirDrop, Handoff and Instant Hotspot.",
            "Hace funcionar AirDrop, Handoff e Instant Hotspot.",
            "sharingd(8)";
        "rapportd" => "Connects your Apple devices with each other, for example to pass on phone calls.",
            "Conecta tus dispositivos Apple entre sí, por ejemplo para pasar llamadas de uno a otro.",
            "rapportd(8)";
        "nearbyd" => "Senses how close other devices are.",
            "Detecta a qué distancia están otros dispositivos.",
            "nearbyd(8)";
        "UniversalControl" => "Lets you use one keyboard and mouse with several Apple devices.",
            "Permite usar el mismo teclado y ratón con varios dispositivos Apple.",
            "UniversalControl(8), https://support.apple.com/102459";
        "SidecarDisplayAgent" => "Lets you use an iPad as a second display.",
            "Permite usar un iPad como segunda pantalla.",
            "SidecarDisplayAgent(8), https://support.apple.com/102597";
        "remoted" => "Discovers remote devices and services.",
            "Encuentra dispositivos y servicios remotos.",
            "remoted(8)";
        "replicatord" => "Syncs the data of iPhone widgets and of iPhone Mirroring.",
            "Sincroniza los datos de los widgets del iPhone y de Duplicación del iPhone.",
            "replicatord(8)";
        "usbmuxd" => "Communicates with an iPhone or iPad over a cable or Wi-Fi.",
            "Se comunica con un iPhone o iPad por cable o por Wi-Fi.",
            "usbmuxd(8)";
        "AMPDeviceDiscoveryAgent" => "Detects an iPhone, iPad or iPod connected to this Mac.",
            "Detecta un iPhone, iPad o iPod conectado a este Mac.",
            "AMPDeviceDiscoveryAgent(8)";
        "AMPDevicesAgent" => "Syncs content with a connected iPhone, iPad or iPod.",
            "Sincroniza contenidos con un iPhone, iPad o iPod conectado.",
            "AMPDevicesAgent(8)";
        "homed" => "Controls the accessories of the Home app.",
            "Controla los accesorios de la app Casa.",
            "homed(8)";
        "tvremoted" => "Finds and connects to Apple TV devices on your network.",
            "Encuentra los Apple TV de tu red y se conecta a ellos.",
            "tvremoted(8)";
        "cupsd" => "Manages printers and print jobs.",
            "Gestiona las impresoras y los trabajos de impresión.",
            "cupsd(8)";
        "homeenergyd" => "Manages home energy for the Home app.",
            "Gestiona la energía de tu hogar para la app Casa.",
            "homeenergyd(8)";
        "nfcd" => "Controls the NFC chip.",
            "Controla el chip NFC.",
            "nfcd(8)";
        "AirPlay Receiver" => "Receives what other devices share with this Mac through AirPlay.",
            "Recibe lo que otros dispositivos comparten con este Mac mediante AirPlay.",
            "https://support.apple.com/102661";
        "AirPlayUIAgent" => "Supports screen mirroring with AirPlay.",
            "Da servicio a la duplicación de pantalla con AirPlay.",
            "https://support.apple.com/102661";
        "gamecontrollerd" => "Decides which app uses each connected game controller.",
            "Decide qué app usa cada mando de juego conectado.",
            "gamecontrollerd(8)";
        "hidd" => "Handles what you do with the keyboard, the mouse and other input devices.",
            "Gestiona lo que haces con el teclado, el ratón y otros dispositivos de entrada.",
            "https://www.howtogeek.com/310378/what-is-hidd-and-why-is-it-running-on-my-mac/";
        "audioaccessoryd" => "Manages AirPods and other audio accessories, and when they switch devices.",
            "Gestiona los AirPods y otros accesorios de audio, y cuándo cambian de dispositivo.",
            "https://github.com/LorcanChinnock/warble/issues/285, https://github.com/cyanicr/podsmute";
        "ContinuityCaptureAgent" => "Lets you use an iPhone as the camera or microphone of the Mac.",
            "Permite usar un iPhone como cámara o micrófono del Mac.",
            "https://plumby.app/processes/continuitycaptureagent, https://bytetally.app/en/process/continuitycaptureagent/";
        "SidecarRelay" => "Coordinates the apps that use Sidecar, which turns an iPad into a second display.",
            "Coordina las apps que usan Sidecar, que convierte un iPad en una segunda pantalla.",
            "SidecarRelay(8), https://support.apple.com/102597";
        "useractivityd" => "Takes part in Handoff and Universal Clipboard.",
            "Interviene en Handoff y en el Portapapeles universal.",
            "UASharedPasteboardProgressUI(8), https://www.usenix.org/system/files/sec21-stute.pdf";
    }
    Location {
        "locationd" => "Works out where the Mac is and controls which apps can know it.",
            "Calcula dónde está el Mac y controla qué apps pueden saberlo.",
            "locationd(8)";
        "CoreLocationAgent" => "Asks you whether an app can use your location.",
            "Te pregunta si una app puede usar tu ubicación.",
            "CoreLocationAgent(8)";
        "routined" => "Learns the places you usually go to so it can predict visits.",
            "Aprende los lugares a los que sueles ir para prever tus visitas.",
            "routined(8)";
        "findmydeviced" => "Runs Find My for this Mac.",
            "Hace funcionar Buscar para este Mac.",
            "findmydeviced(8)";
        "findmydevice-user-agent" => "Supports Find My on this Mac for the user who is logged in.",
            "Da servicio a Buscar en este Mac para el usuario que ha iniciado sesión.",
            "findmydevice-user-agent(8)";
        "findmylocateagent" => "Supports Find My for the user who is logged in.",
            "Da servicio a Buscar para el usuario que ha iniciado sesión.",
            "findmylocateagent(8)";
        "mapspushd" => "Shows notifications of Maps and protects data such as your favorites in it.",
            "Muestra las notificaciones de Mapas y protege datos como tus favoritos de la app.",
            "mapspushd(8)";
        "mapssyncd" => "Syncs your Maps data with iCloud.",
            "Sincroniza tus datos de Mapas con iCloud.",
            "mapssyncd(8)";
        "findmybeaconingd" => "Manages the signals this Mac sends for Find My.",
            "Gestiona las señales que emite este Mac para Buscar.",
            "findmybeaconingd(8)";
        "searchpartyd" => "Lets Find My locate devices that are offline.",
            "Permite que Buscar localice dispositivos sin conexión.",
            "https://arxiv.org/pdf/2103.02282";
        "searchpartyuseragent" => "Communicates with Apple servers so that Find My can locate offline devices.",
            "Se comunica con los servidores de Apple para que Buscar localice dispositivos sin conexión.",
            "https://arxiv.org/pdf/2103.02282";
    }
    Diagnostics {
        "analyticsd" => "Collects diagnostics and usage data if you have agreed to it.",
            "Recopila datos de diagnóstico y uso si has dado tu consentimiento.",
            "analyticsd(1)";
        "analyticsagent" => "Collects diagnostics and usage data of your session.",
            "Recopila datos de diagnóstico y uso de tu sesión.",
            "analyticsagent(8)";
        "audioanalyticsd" => "Collects data about the use of sound if you have agreed to it.",
            "Recopila datos sobre el uso del sonido si has dado tu consentimiento.",
            "audioanalyticsd(8)";
        "rtcreportingd" => "Collects diagnostics and usage data if you have agreed to it.",
            "Recopila datos de diagnóstico y uso si has dado tu consentimiento.",
            "rtcreportingd(8)";
        "diagnostics_agent" => "Prepares diagnostics and usage data to send to Apple.",
            "Prepara datos de diagnóstico y uso para enviarlos a Apple.",
            "diagnostics_agent(8)";
        "SubmitDiagInfo" => "Sends diagnostics to Apple if you have agreed to it.",
            "Envía datos de diagnóstico a Apple si has dado tu consentimiento.",
            "SubmitDiagInfo(8)";
        "ReportCrash" => "Writes a report when an app or process quits unexpectedly.",
            "Escribe un informe cuando una app o un proceso se cierra de forma inesperada.",
            "ReportCrash(8)";
        "spindump" => "Writes a report when an app that does not respond is forced to quit.",
            "Escribe un informe cuando se fuerza la salida de una app que no responde.",
            "spindump(8)";
        "CrashReporterSupportHelper" => "Helps macOS handle crash reports.",
            "Ayuda a macOS a gestionar los informes de fallos.",
            "CrashReporterSupportHelper(8)";
        "feedbackd" => "Opens the tools used to send feedback to Apple.",
            "Abre las herramientas que sirven para enviar comentarios a Apple.",
            "feedbackd(8)";
        "logd" => "Collects the log messages of macOS and apps.",
            "Reúne los mensajes de registro de macOS y de las apps.",
            "logd(8)";
        "logd_helper" => "Helps logd manage the log messages.",
            "Ayuda a logd a gestionar los mensajes de registro.",
            "logd_helper(8)";
        "diagnosticd" => "Shows log messages live in Console.",
            "Muestra los mensajes de registro en directo en Consola.",
            "diagnosticd(8)";
        "syslogd" => "Receives and stores log messages.",
            "Recibe y guarda mensajes de registro.",
            "syslogd(8)";
        "systemstats" => "Keeps statistics about how much power the Mac uses.",
            "Guarda estadísticas sobre la energía que consume el Mac.",
            "systemstats(8)";
        "PerfPowerServices" => "Stores data about the performance and power use of the Mac.",
            "Guarda datos sobre el rendimiento y el consumo del Mac.",
            "PerfPowerServices(8)";
        "coresymbolicationd" => "Keeps the names of functions in macOS libraries for diagnostic tools.",
            "Guarda los nombres de las funciones de las bibliotecas de macOS para el diagnóstico.",
            "coresymbolicationd(8)";
        "inputanalyticsd" => "Collects diagnostics about user input if you have agreed to it.",
            "Recopila datos de diagnóstico sobre la entrada del usuario si has dado permiso.",
            "inputanalyticsd(8)";
        "osanalyticshelper" => "Writes and sends diagnostic reports that help Apple improve its products.",
            "Escribe y envía informes de diagnóstico que ayudan a Apple a mejorar sus productos.",
            "osanalyticshelper(8)";
        "diagnosticservicesd" => "Helps send diagnostics and usage data.",
            "Ayuda a enviar datos de diagnóstico y de uso.",
            "diagnosticservicesd(8)";
        "cloudtelemetryd" => "Handles the usage events that macOS records.",
            "Gestiona los eventos de uso que registra macOS.",
            "cloudtelemetryd(8)";
        "sysmond" => "Gathers the figures about processes that Activity Monitor shows.",
            "Reúne los datos de los procesos que muestra Monitor de Actividad.",
            "https://mackeeper.com/blog/sysmond-mac-high-cpu/, https://macsecurity.net/view/521-sysmond-high-cpu-problem-mac";
        "spindump_agent" => "Helps spindump, which creates reports about apps that stop responding.",
            "Ayuda a spindump, que crea informes sobre las apps que dejan de responder.",
            "spindump_agent(8), spindump(8)";
        "ReportMemoryException" => "Writes a report when a process goes over its memory limit.",
            "Escribe un informe cuando un proceso supera su límite de memoria.",
            "ReportMemoryException(8)";
    }
    System {
        "MTLCompilerService" => "Prepares the graphics code of apps to run on this Mac's GPU.",
            "Prepara el código gráfico de las apps para la GPU de este Mac.",
            "https://developer.apple.com/videos/play/wwdc2020/10615/";
        "kernel_task" => "Is the core of macOS, and also helps keep the processor from getting too hot.",
            "Es el núcleo de macOS y también ayuda a evitar que el procesador se caliente demasiado.",
            "https://support.apple.com/102172";
        "launchd" => "Starts and manages the processes that run in the background.",
            "Inicia y gestiona los procesos que funcionan en segundo plano.",
            "launchd(8)";
        "kernelmanagerd" => "Loads the extensions and drivers that hardware and apps need.",
            "Carga las extensiones y los controladores que necesitan los dispositivos y las apps.",
            "kernelmanagerd(8)";
        "KernelEventAgent" => "Warns you when a disk is full or a file server does not respond.",
            "Te avisa cuando un disco está lleno o un servidor de archivos no responde.",
            "KernelEventAgent(8)";
        "runningboardd" => "Keeps processes in the right state while something needs them.",
            "Mantiene los procesos en el estado adecuado mientras algo los necesita.",
            "runningboardd(8)";
        "launchservicesd" => "Keeps track of which apps are open.",
            "Lleva el control de las apps que están abiertas.",
            "launchservicesd(1)";
        "UserEventAgent" => "Reacts to events in the system on behalf of other processes.",
            "Responde a lo que ocurre en el sistema en nombre de otros procesos.",
            "UserEventAgent(8)";
        "cfprefsd" => "Reads and saves the settings of apps and macOS.",
            "Lee y guarda los ajustes de las apps y de macOS.",
            "cfprefsd(8)";
        "distnoted" => "Passes messages between apps when something changes.",
            "Transmite mensajes entre las apps cuando algo cambia.",
            "distnoted(8)";
        "notifyd" => "Tells processes about events in the system.",
            "Avisa a los procesos de lo que ocurre en el sistema.",
            "notifyd(8)";
        "appleeventsd" => "Passes on the instructions that apps send to each other.",
            "Transmite las instrucciones que las apps se envían entre sí.",
            "appleeventsd(8)";
        "backgroundtaskmanagementd" => "Manages the items that open at login or run in the background.",
            "Gestiona los ítems que se abren al iniciar sesión o funcionan en segundo plano.",
            "backgroundtaskmanagementd(8)";
        "BackgroundTaskManagementAgent" => "Shows notifications about items that open at login or run in the background.",
            "Muestra notificaciones sobre los ítems que se abren al iniciar sesión o funcionan en segundo plano.",
            "BackgroundTaskManagementAgent(8)";
        "smd" => "Lets apps add items that open at login or run in the background.",
            "Permite que las apps añadan ítems que se abren al iniciar sesión o funcionan en segundo plano.",
            "smd(8), https://developer.apple.com/documentation/servicemanagement";
        "powerd" => "Manages the energy settings of the Mac.",
            "Gestiona los ajustes de energía del Mac.",
            "powerd(1)";
        "timed" => "Keeps the clock of the Mac on time.",
            "Mantiene en hora el reloj del Mac.",
            "timed(8)";
        "clocksyncd" => "Keeps clocks in step for apps that need precise time.",
            "Sincroniza relojes para las apps que necesitan una hora precisa.",
            "clocksyncd(1)";
        "cron" => "Runs commands at the times set for them.",
            "Ejecuta comandos a las horas programadas.",
            "cron(8)";
        "watchdogd" => "Checks that macOS keeps responding, and restarts the Mac if it does not.",
            "Comprueba que macOS sigue respondiendo y, si no es así, reinicia el Mac.",
            "watchdogd(8)";
        "eligibilityd" => "Works out which features are available on this Mac.",
            "Determina qué funciones están disponibles en este Mac.",
            "eligibilityd(8)";
        "mobileassetd" => "Downloads extra components of macOS, such as those of Siri.",
            "Descarga componentes adicionales de macOS, como los de Siri.",
            "https://eclecticlight.co/2026/03/09/how-macos-26-tahoe-updates-3-catalogues-and-preparing-to-download/";
        "assetsubscriptiond" => "Downloads files that macOS needs with its current settings.",
            "Descarga archivos que macOS necesita con su configuración actual.",
            "assetsubscriptiond(8)";
        "softwareupdated" => "Finds and installs software updates.",
            "Busca e instala actualizaciones de software.",
            "softwareupdated(8)";
        "installd" => "Installs software packages.",
            "Instala paquetes de software.",
            "installd(8)";
        "system_installd" => "Helps install software packages.",
            "Ayuda a instalar paquetes de software.",
            "system_installd(8)";
        "appstoreagent" => "Supports the App Store.",
            "Da servicio al App Store.",
            "appstoreagent(8)";
        "storekitagent" => "Supports purchases inside apps.",
            "Da servicio a las compras dentro de las apps.",
            "storekitagent(8), https://developer.apple.com/documentation/storekit";
        "pkd" => "Manages the extensions that apps add to macOS.",
            "Gestiona las extensiones que las apps añaden a macOS.",
            "pkd(8)";
        "sysextd" => "Manages system extensions, which add features to macOS.",
            "Gestiona las extensiones del sistema, que añaden funciones a macOS.",
            "sysextd(8)";
        "suhelperd" => "Helps install software updates.",
            "Ayuda a instalar las actualizaciones de software.",
            "suhelperd(8)";
        "gamepolicyd" => "Adjusts the resources of the Mac while you play a game.",
            "Ajusta los recursos del Mac mientras juegas.",
            "gamepolicyd(8)";
        "dasd" => "Decides when background tasks run.",
            "Decide cuándo se ejecutan las tareas en segundo plano.",
            "https://www.howtogeek.com/357437/what-is-dasd-and-why-is-it-running-on-my-mac/, https://bytetally.app/en/process/dasd/";
        "coreduetd" => "Keeps track of how the Mac is used and of its energy use.",
            "Lleva la cuenta de cómo se usa el Mac y de su consumo de energía.",
            "https://eclecticlight.co/2017/11/04/this-is-what-happens-when-sierras-backups-become-irregular/, https://en.soydemac.com/What-is-CoreDue-TD-on-Mac-and-how-to-fix-its-high-CPU-usage/";
        "knowledge-agent" => "Records how you use the Mac so that macOS can make suggestions.",
            "Registra cómo usas el Mac para que macOS pueda hacer sugerencias.",
            "https://en.soydemac.com/What-is-CoreDue-TD-on-Mac-and-how-to-fix-its-high-CPU-usage/";
        "biomed" => "Passes on events as they happen to the processes that ask for them.",
            "Transmite lo que va ocurriendo a los procesos que lo piden.",
            "biomed(8)";
        "BiomeAgent" => "Passes on events as they happen to the processes that ask for them.",
            "Transmite lo que va ocurriendo a los procesos que lo piden.",
            "BiomeAgent(8)";
        "ospredictiond" => "Predicts the conditions of the system.",
            "Predice las condiciones del sistema.",
            "ospredictiond(1)";
        "lsd" => "Keeps the list of installed apps and helps open them.",
            "Mantiene la lista de las apps instaladas y ayuda a abrirlas.",
            "https://eclecticlight.co/2023/03/11/whos-managing-my-apps/";
        "triald" => "Downloads the settings with which Apple tests and introduces features.",
            "Descarga los ajustes con los que Apple prueba e introduce funciones.",
            "https://plumby.app/processes/triald, https://bytetally.app/en/process/triald/";
        "triald_system" => "Downloads the settings with which Apple tests and introduces features.",
            "Descarga los ajustes con los que Apple prueba e introduce funciones.",
            "https://plumby.app/processes/triald, https://bytetally.app/en/process/triald/";
        "appstored" => "Finds, downloads and installs the apps of the App Store and their updates.",
            "Busca, descarga e instala las apps del App Store y sus actualizaciones.",
            "appstored(8), https://eclecticlight.co/2021/04/30/how-to-get-the-best-out-of-the-app-store/";
        "promotedcontentd" => "Supports the advertising of Apple, such as the ads in the App Store.",
            "Da servicio a la publicidad de Apple, como los anuncios del App Store.",
            "https://bytetally.app/en/process/promotedcontentd/, https://arxiv.org/html/2610.05475v1";
        "PowerChime" => "Plays a sound when you connect the Mac to power.",
            "Emite un sonido cuando conectas el Mac a la corriente.",
            "https://osxdaily.com/2015/04/15/play-chime-sound-effect-when-macbook-power-connects/";
    }
}
