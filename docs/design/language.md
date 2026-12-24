# Languages

The window is in English and Spanish (`Lang` in `src/lang.rs`). Every text lives in `src/texts.rs`, with both languages side by side in the same entry, compiled into the binary: nothing is loaded at launch, it works the same with and without an app bundle, and a missing translation does not compile. The areas and sentences of macOS processes are the exception: they are in `src/known.rs`, `src/known/entries.rs` and `src/known/extensions.rs`, beside their sources, with both languages in each entry too. macOS chooses the language, by the same matching it applies to a bundle's localisations. `CFBundleLocalizations` in `scripts/Info.plist` declares both, so what AppKit adds (Services, the Edit menu's own items) follows too.

**To add a text,** add an entry to the table in `src/texts.rs` and use its name:

- `texts!` for a fixed text: `NAME = "English", "Español";`
- `messages!` for one with values, by name, in the order each language needs: `name(app) = "Quit {app}?", "¿Salir de {app}?";`
- `plurals!` for one with a count, with the singular and plural of each language. Never build a plural or a sentence from pieces.

`cargo test` fails when a text is the same in both languages without being listed in `SAME`, when a placeholder is missing from one, and when a literal in the window's code looks like a text outside the table: a capital first, several words, or one lowercase word that is not a listed identifier. No test can judge a meaning; only Quit, Force Quit and Cancel are pinned. Try the window with `target/release/monirust -AppleLanguages "(es)"`, at the default and minimum widths.

**Spanish of Spain,** with the words of the Spanish Activity Monitor and macOS where they exist, and as short as the space needs:

| English | Spanish | | English | Spanish |
| --- | --- | --- | --- | --- |
| Memory / Disk / Network / Energy | Memoria / Disco / Red / Energía | | Quit / Force Quit / Reopen | Salir / Forzar salida / Volver a abrir |
| Leftovers / Unknown / Startup | Olvidados / Desconocidos / Inicio automático | | Turn Off / Turn On | Desactivar / Activar |
| Threads | Subprocesos | | CPU Time | Tiempo de CPU |
| Compressed Memory | Memoria comprimida | | Preventing Sleep | Impedir entrada en reposo |
| GPU Time | Tiempo de GPU | | GPU Use | Uso de la GPU |
| Get Info | Obtener información | | Show in Finder | Mostrar en el Finder |
| Widgets and Extensions | Widgets y extensiones | | Search the Web | Buscar en internet |
| Container | Contenedor | | Stop (a container) | Detener |

Buttons and menu commands use the infinitive (Cancelar, Copiar); sentences address the user as «tú». Quotes are “ ” in both languages, as in macOS.

**Not translated:** `monirust-cli` and its JSON, with the names of apps in them, logs, the names of processes, release notes, and anything stored or compared (view keys, column identifiers, defaults), which never depends on the language.

## Names of Apple's apps

They come from macOS, not from `src/texts.rs`: `NSFileManager.displayNameAtPath`, which gives what Finder shows. macOS answers in the language it chooses for monirust among those in `CFBundleLocalizations`, by the same preferences as our texts, so the names follow the Language menu and, like the texts, change on reopening; with neither language preferred they are English too. Outside an app bundle nothing declares Spanish and they stay in English: try them with a bundle, such as that of `scripts/try-window.sh start --lang es`. Only the window asks for them (`app_names::use_finder_names`). Which apps have one is in [Process table](table.md).

## Language menu

**Language** checks what is in force: System Default, or the language monirust would use for whatever `AppleLanguages` holds in its own defaults, which is also where System Settings writes its per-app choice (`es-ES` checks Español; a language we do not have checks the one shown instead, English). Choosing a language writes that key and System Default removes it. AppKit reads the key only at launch, so a change applies when monirust opens again: if the language would differ from the one on screen, a sheet offers **Reopen Now** (default) and **Later**. Reopening starts the new copy the way an update does, and the old one quits when the new one has started; the view, its sort and its columns are saved first. Outside an app bundle the sheet only says when the change applies. The submenu is disabled while a sheet is attached, a clean-up is quitting what was ticked, containers are being stopped or an app is quitting to be opened again.
