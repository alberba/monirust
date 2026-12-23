//! What the extensions of macOS do, by the extension point they declare.
//!
//! For a process without an entry of its own. It says what every extension of
//! that kind does, never what one of them does. Only extension points whose
//! purpose was read somewhere are here, under the same rules as the entries:
//! an unknown one is left out.

use super::{Area, Known};
use crate::lang::Text;

macro_rules! points {
    ($($name:literal => $area:ident, $en:literal, $es:literal, $source:literal;)*) => {
        pub(super) static KNOWN: &[Known] = &[$(Known {
            name: $name,
            area: Area::$area,
            text: Text { en: $en, es: $es },
            source: $source,
        },)*];
    };
}

points! {
    "com.apple.spotlight.import" => Spotlight,
        "Lets Spotlight search the contents of more kinds of files.",
        "Permite a Spotlight buscar en el contenido de más tipos de archivo.",
        "https://developer.apple.com/documentation/technologyoverviews/app-extensions, https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    "com.apple.spotlight.index" => Spotlight,
        "Keeps the contents of an app up to date in searches.",
        "Mantiene al día en las búsquedas el contenido de una app.",
        "https://developer.apple.com/documentation/technologyoverviews/app-extensions, https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    "com.apple.appintents-extension" => Siri,
        "Offers what an app can do to Siri, Spotlight and Shortcuts.",
        "Ofrece lo que puede hacer una app a Siri, Spotlight y Atajos.",
        "https://developer.apple.com/documentation/appintents, https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    "com.apple.intents-service" => Siri,
        "Lets Siri, Shortcuts or widgets use what an app offers.",
        "Permite que Siri, Atajos o los widgets usen lo que ofrece una app.",
        "https://developer.apple.com/documentation/sirikit, https://developer.apple.com/documentation/sirikit/creating-an-intents-app-extension";
    "com.apple.ctk-tokens" => Security,
        "Lets you sign in with a smart card or another security device.",
        "Permite identificarse con una tarjeta inteligente u otro dispositivo de seguridad.",
        "https://developer.apple.com/documentation/technologyoverviews/app-extensions, https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    "com.apple.widgetkit-extension" => Desktop,
        "Provides widgets or controls, such as those in Control Center.",
        "Ofrece widgets o controles, como los del centro de control.",
        "https://developer.apple.com/documentation/widgetkit, https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    "com.apple.wallpaper" => Desktop,
        "Provides wallpapers.",
        "Ofrece fondos de pantalla.",
        "https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    "com.apple.screensaver" => Desktop,
        "Provides a screen saver.",
        "Ofrece un salvapantallas.",
        "https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    "com.apple.textinputmethod-services" => Desktop,
        "Provides an input method for typing.",
        "Ofrece un método de entrada para escribir.",
        "https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/, https://developer.apple.com/documentation/inputmethodkit";
    "com.apple.fileprovider-nonui" => Files,
        "Lets other apps open the files that an app or service keeps.",
        "Permite a otras apps abrir los archivos que guarda una app o un servicio.",
        "https://developer.apple.com/documentation/fileprovider, https://developer.apple.com/documentation/technologyoverviews/app-extensions";
    "com.apple.quicklook.preview" => Files,
        "Shows previews of some kinds of files.",
        "Muestra previsualizaciones de algunos tipos de archivo.",
        "https://developer.apple.com/documentation/technologyoverviews/app-extensions, https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    "com.apple.quicklook.thumbnail" => Files,
        "Creates thumbnails of some kinds of files.",
        "Crea miniaturas de algunos tipos de archivo.",
        "https://developer.apple.com/documentation/quicklookthumbnailing, https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
    "com.apple.Settings.extension.ui" => System,
        "Adds a panel to System Settings.",
        "Añade un panel a Ajustes del Sistema.",
        "https://eclecticlight.co/2025/04/23/an-overview-of-app-extensions-and-plugins-in-macos-sequoia/";
}
