# Recherche: Noctalia und Dux/DankMaterialShell (2026-12-19)

Quellen: READMEs und Architektur-Dokumente auf GitHub (siehe unten). Fakten stammen von den Seiten; Schlussfolgerungen sind als solche markiert.

## Noctalia v5 (noctalia-dev/noctalia, Beta)

**Großer Fund: v5 ist kein Quickshell/QML mehr.**
> „built directly on Wayland and OpenGL ES with no Qt or GTK dependency“

- C++23, Meson. Ein Grund für den Wechsel weg von Quickshell wird nirgends genannt.
- Eigener **retained Scene Graph** (`Node`, `measure()`/`arrange()`, `Flex`, `ui::row`/`ui::column`); Widgets nach dem Schema `create()`/`layout()`/`update()`
- **Frame-Phasen**: `PrepareFrame` (Animationen) → `Update` (State-Sync) → `Layout` → `Render` (nur Zeichnen, keine Mutation)
- Änderungen über `requestUpdate()`/`requestLayout()`/`requestRedraw()`; kein synchrones Rendern aus dem Wayland-Dispatch
- **Ein poll-basierter Main-Loop**: Wayland, D-Bus, inotify und Timer liefern jeweils ein fd (`PollSource`)
- Worker-Threads nur für Bilddekodierung, Blur und Templates
- Rendering: GLES/EGL. Text: Pango und Cairo, als Textur hochgeladen. Bilder: Wuffs, webp, jxl, rsvg, heif (per dlopen)
- **Konfiguration**: TOML mit Hot Reload. Aufgeteilt in `settings.toml` (Overrides aus der GUI), `state.toml` (interner Zustand) und `plugin.toml`; Schema als C++-Structs
- **Plugins in Luau**, vertrauenswürdig, ohne Sandbox. Entry-Typen: `widget`, `shortcut`, `service`, `desktop_widget`, `launcher_provider`, `panel`, `layer`
- **Compositoren**: Abstraktion über `WaylandExtension`s; niri über eine eigene `NiriRuntime`-IPC, nicht über die CLI
- Abhängigkeiten (Auswahl): sdbus-cpp, pipewire/wireplumber, polkit, pam, libsecret, curl, libqalculate, libical, tomlplusplus, freetype/fontconfig/harfbuzz/pango/cairo, jemalloc. Insgesamt rund 30 Bibliotheken.

**Funktionsumfang**: Bars pro Monitor (Workspaces, Taskbar, Tray, Media, Netzwerk, Akku, Helligkeit, Wetter, Clipboard, eigene Skript-Widgets), Dock, Launcher, Control Center, Benachrichtigungen (Toasts und Verlauf), Wallpaper-Picker, OSD, Lockscreen, Session-Panel, Desktop-Widgets, Einstellungs-GUI, IPC.

## Dux Modular Shell („DMS“, duxlabs-dev/dux-shell)

Die README nennt DankMaterialShell nicht. danklinux.com leitet aber auf duxlabs.dev weiter, das passt zur Umbenennung.

- **Zwei Prozesse**: ein Go-Daemon (`core/`, die CLI `dms`) und eine QML-UI (`quickshell/`, eigene `dux-qt-runtime`)
- Funktionen: dynamisches Theming aus dem Wallpaper (matugen, dank16), auch für GTK, Qt, Terminals und Editoren; Systemmonitor (CPU/RAM/GPU, Prozessliste); Spotlight-Launcher (Apps, Dateien, Emoji, Fenster, Rechner, Befehle, Plugins); Control Center (Netzwerk, Bluetooth, Audio, Displays, Nachtmodus); Benachrichtigungen mit Gruppierung; MPRIS, Kalender, Wetter, Clipboard mit Bildvorschau; Lockscreen, Idle, Auto-Suspend; Greeter-Einstellungen; Plugin-Registry mit Lockfile
- Steuerung über `dms ipc call <modul> <aktion>`
- Ersetzt nach eigener Aussage waybar, swaylock, swayidle, mako, fuzzel und polkit

## Schlussfolgerungen (eigene)

1. **Beide großen Shells sind QML allein entwachsen.** Noctalia hat komplett nach nativem C++ gewechselt, DMS lagert die Systemintegration in Go aus. Das bestätigt die Grundidee „nativ und typisiert“.
2. **Noctalia v5 hat dasselbe Architekturmuster wie unser Plan**: Scene Graph, Frame-Phasen und ein Event-Loop für alle Quellen. Unsere kompilierten Bindings entsprechen der Phase `Update`, und `requestLayout` wird vom Compiler erzeugt statt von Hand geschrieben.
3. **Noctalia trennt Kern (C++) und Erweiterungen (Luau).** Unser Alleinstellungsmerkmal wäre eine einzige Sprache für beides: so schnell wie der Kern und so bequem wie das Skripting, mit Typprüfung und Hot Reload.
4. **Der Großteil der Arbeit ist Systemintegration, nicht die Sprache**: rund 30 Bibliotheken (DBus, PipeWire, PAM, polkit, Secrets, Bildformate, Kalender, Rechner). Die Sprache ist vielleicht 20 % des Aufwands.
5. Noctalias Plugin-Entry-Typen sind eine gute Vorlage für die Modul- und Plugin-API.

## Quellen
- https://github.com/noctalia-dev/noctalia (README, ARCHITECTURE.md, BUILDING.md)
- https://noctalia.dev/ethos
- https://github.com/duxlabs-dev/dux-shell (README)
- https://quickshell.org/docs/v0.1.0/guide/faq

## rune (github.com/anomalyco/rune), gelesen 2026-12-20 (HEAD 311cae7)
Rust-UI-Framework „für Agenten“, pre-release, keine PRs. Eigene GPU-Backends (Metal/DX12/Vulkan/WebGPU), wgpu und naga
ausgebaut, eigener WGSL-Compiler, eigenes Layout (rune-layout), eigener Font-Stack, gebündelte Fonts (Inter, IBM Plex Mono).
Für uns brauchbar:
- Headless mit echtem Renderer, virtueller Uhr, `--snap`, `--tree`, `--script` (wie unser `--headless --snapshot`).
- CPU-Orakel `rune-ref` vergleicht GPU-Pixel gegen eine skalare Referenz mit Toleranz (`compare(.., tolerance: u8)`),
  Layer-Tests verlangen max. 1 LSB Abweichung.
- Inspect-Socket: JSON-RPC 2.0 über Unix-Socket; Methoden hello, windows, tree, tree.diff, a11y.audit, find, action,
  capture.save, snap, input, wait, clock, window.*, record.*, quit. `find` nach role/key/testId/label/text;
  `action` mit Revision (veraltete Revision → Fehler). `input`: move/down/up/click/drag/type/key/wheel/... (Hover über move).
  MCP-Adapter `rune inspect mcp` über dem Socket.
- Styling: Builder-Methoden (`.fill().radius()`, `hover_fill`), Tokens/Themes in rune-core, kein Tailwind.
- Generierter, grepbarer API-Index (`docs/api-index.md`) für Agenten. Kein explain-System für Fehlercodes.
