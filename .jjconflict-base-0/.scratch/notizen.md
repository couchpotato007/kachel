# Stand der Diskussion (2026-12-19)

Noch keine Entscheidungen, nur Richtung. Daraus werden später Spezifikation und ADRs.

## Ziel
Minimale, an Lua angelehnte Sprache: statisch typisiert mit Hindley-Milner-Inferenz, native Geschwindigkeit.

## Kern (vorgeschlagen)
- `let` (immutable) und `var` (lokal mutierbar); Funktionen und Closures; `if`/`while`/`for`
- Typen: `int` (i64), `float` (f64), `bool`, `byte`, `string`, Tupel
- Strukturelle Records mit Row-Polymorphie; Enums mit Daten plus `match`; `[T]`; `Map[K,V]`; fixe Vektoren `[4]float` (SIMD)
- `defer`, `Result` plus `or_return`, String-Interpolation, Module pro Datei, C-FFI
- Kein `nil`, keine Exceptions, keine Typklassen, keine Operator-Überladung

## Odin-Weg statt Typklassen
Geschlossene eingebaute Constraints `num`, `eq`, `ord`, `hash`, `show` (wie in Elm), die der Compiler strukturell ableitet.
Nach der Monomorphisierung ist alles konkret, es gibt also keine Laufzeitkosten.

## Performance-Hebel
Monomorphisierung, ungeboxte Werte, Records mit festem Layout, keine Lua-Tabellen.

## Speicher (offen)
RC plus Perceus-Reuse (bevorzugt, vor allem für UI) oder Odin-artige Arenen und Allocator.

## Backend
Cranelift: JIT im Dev-Modus für Hot Reload, AOT im Release. Alternativ C erzeugen für einen schnellen Prototyp.

## UI-Richtung
- Baum-Syntax `Name { prop = ..., Kind }` (Lua-Aufrufsyntax `f{...}`)
- `state` plus Bindings mit Abhängigkeiten, die zur Compilezeit bekannt sind (Svelte/Solid-Prinzip, nativ, ohne Virtual DOM)
- Reinheit der Bindings über ein Effekt-Flag in den Funktionstypen
- Einheiten- und Farbliterale `8px`, `200ms`, `#ff4400`
- Vorbild und Abgrenzung: Slint (nur Markup) und QML (JS-Runtime)

## Option: Spezialisierung auf Wayland-Shells für Tiling-WMs
Bars, Panels, Launcher, Benachrichtigungen, OSD, Lockscreen.
Vorbilder: Quickshell (QML), AGS/Astal (TS + GTK), eww, Waybar.
Ideen:
- Eingebaute reaktive Quellen: Compositor-IPC (Hyprland, Sway, niri, river), DBus, PipeWire, `/sys`, Timer, Prozesse
- Typisierte DBus-Bindings, die zur Compilezeit aus Introspection-XML erzeugt werden
- Rendering nur bei Änderungen; im Leerlauf 0 % CPU
- Rust-Runtime: smithay-client-toolkit (layer-shell, session-lock), zbus, cosmic-text, taffy

## Ziel präzisiert (2026-12-19)
Compositor des Nutzers: **niri**. Ziel ist eine vollständige Desktop-Shell im Stil von Noctalia bzw. DankMaterialShell (beide basieren auf Quickshell/QML), nicht nur eine Bar.

Konsequenzen:
- **GPU-Rendering nötig** (wgpu, vello prüfen): flüssige Animationen bei 60–144 Hz, Schatten, Rundungen, Blur. Software-Rendering reicht dafür nicht.
- **Animationen als Sprachkonzept**: animierte Bindings (`width = spring(open ? 300px : 0px)`), Transitions bei `if`/`for`
- **Theming**: Material-3-Farben aus dem Hintergrundbild (Crate `material-colors` prüfen), Theme als reaktiver State
- **DBus-Server, nicht nur Client**: Notification-Daemon und Tray-Host erfordern typisierte Exports
- **Persistente Einstellungen**: eingebauter Constraint `serde` (strukturell abgeleitet), damit Settings-Records automatisch in Dateien gespeichert werden
- **Systemanbindung**: PAM (Lockscreen), freedesktop-Icons und `.desktop`-Dateien (Launcher), Bilder, Clipboard, Popup-Positionierung, Tastaturfokus der Layer-Shell
- **niri-IPC**: `$NIRI_SOCKET`, JSON, Event-Stream (Workspaces, Fenster, Fokus, Tastaturlayout, Overview); Crate `niri-ipc` existiert

## Entscheidungen des Nutzers (2026-12-19)
- Antrieb: **die Sprache selbst und eine extrem schnelle Shell**, ohne C++ oder QML schreiben zu müssen
- **Monitor-Verwaltung** (Auflösung, Skalierung, Position, Profile) ist ein Muss. Noctalia bietet das laut Nutzer nicht und will es auch nicht anbieten.
- **Agent-first**: Code schreibt in Zukunft vor allem ein Agent. Die gesamte Architektur ist darauf ausgelegt, dass ein Agent Sprache und laufende Shell inspizieren und headless rendern kann.

## Agent-first-Architektur (Vorschlag)
- **Compiler als Dienst**: `check` liefert JSON-Diagnosen mit Fix-Vorschlägen, Typ an einer Position, Definitionen und Referenzen; LSP nutzt dieselbe API
- **Headless-Rendering**: eine Komponente mit festem State und gemockten Quellen als PNG rendern; deterministisch (gebündelte Fonts, feste Zeit, Software-Rasterizer als Referenz); Snapshot-Tests
- **Inspektion der laufenden Shell** über einen Socket und als **MCP-Server**: Scene-Tree als JSON (Typ, Bounds, Props, Bindings, State), State lesen und setzen, Events einspeisen (Klick, Taste), Screenshot einzelner Surfaces, Logs, Hot Reload, Ausdrücke im Kontext auswerten
- **Mockbare Quellen**: jede Quelle (niri, DBus, PipeWire …) ist ein typisiertes Interface mit Fake-Implementierung; echte Event-Streams lassen sich aufzeichnen und abspielen
- **Kompakte Sprachreferenz** in einer Datei, die in den Agent-Kontext passt; Doku wird aus den Typen generiert
- Statische Typen und HM sind dabei Leitplanken für den Agenten: schnelle, präzise Fehler statt Laufzeit-`undefined`

## Monitor-Verwaltung mit niri (prüfen)
- Laufzeitänderungen über niri-IPC (`niri msg output …`) bzw. das Protokoll wlr-output-management
- Dauerhaft speichern heißt: die `output`-Blöcke in niris `config.kdl` schreiben
- Profile pro Monitor-Kombination (wie kanshi), visueller Anordnungs-Editor

Meilensteine (Vorschlag):
1. Kernsprache mit Cranelift-JIT, ohne UI
2. Runtime: Layer-Shell-Bar mit niri-Workspaces und Uhr, GPU-Renderer, Hot Reload
3. Animationen, Popups und Panels, Theming
4. Notification-Server, Launcher, OSD, Media/Audio
5. Lockscreen, Einstellungs-UI, Control Center (Netzwerk, Bluetooth, Energie)
