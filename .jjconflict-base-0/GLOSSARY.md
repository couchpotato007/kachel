# Glossary

- **Action**: an operation a service offers, such as focusing a workspace or setting a volume.
- **Activation token**: the compositor's permission for a program to take focus at a click. The shell asks for one at a click and hands
  it to the program before the action (ADR 0103, point 5); the real bus does not show it yet.
- **Desktop file id**: a desktop file's path below its `applications` directory, without `.desktop`, with `/` as `-` (`firefox`, `org.example.Mail`). It is the id of a program in `kachel/apps` and, for most windows, their app id.
- **App**: an installed program as its `.desktop` file describes it, with name, icon and actions. Not a *window*, which is what a running one
  shows.
- **Background**: the surface behind all windows of an output. The wallpaper is a picture that may be shown there.
- **Backlight**: the light of a built-in display panel, which the kernel lists in `/sys/class/backlight`, with its level and maximum. `kachel/brightness` sets it through logind. Not the brightness of an *external monitor*.
- **Administrator question**: the system's request that the user confirm an action with a password or another step, because a program needs administrator rights.
- **Binding**: a property expression in an element that reads state, a derived value or a source; re-evaluated when
  a dependency changes. Only this meaning: the connection to a system component is a *service*, not a binding.
- **Bytes**: the opaque type of a payload that is an array of bytes (`ay` on the bus), with its length, and its text when it is UTF-8
  (`dbus.text_of`): not `Array[int]` and not a string. Services make one, and `dbus.bytes_of` makes one from a text; `Regex` is the same kind of type.
- **Card**: a piece of sound hardware or a connected headset, with *profiles* (which devices it offers and in which quality or codec) and *ports* (such as
  speakers or headphones). Not a *sound output*, which is one device that a card offers.
- **Clipboard history**: the texts and pictures that were on the clipboard, kept in memory while the shell runs (ADR 0115); `kachel/clipboard`
  lists and changes it. Not the *clipboard*, which is the one current content.
- **Component**: a named, reusable piece of UI that takes props and produces an element tree, with its own scope.
- **Computed values**: the values an element shows after its properties, its active modifiers, its inherited values and its
  running motions are combined; what layout and paint read, and what the scene JSON shows under `computed`.
- **Constraint**: one of the built-in, closed set `num eq ord hash show serde` on a type variable. Not user-extensible.
- **Control center**: the panel of a shell for the switches and levels of the machine: network, Bluetooth, power, sound and brightness. Not the
  *settings*, which are about the shell itself.
- **Cover**: the picture of a media track, which its player names by an `https` address (`mpris:artUrl`); it is loaded into a cache and
  shown in the media card (ADR 0104). Not an *icon*, which is a name in a theme.
- **D-Bus**: the message bus of the desktop. The *session bus* is the one of the user's session, the *system bus* the one of the
  machine; a program is a client of both and serves objects on both, on the system bus without a name (ADR 0102, ADR 0116).
- **Held descriptor**: a file descriptor that a call's answer brought (logind's `Inhibit` gives one). A program holds it with `dbus.hold`
  and closes it with `dbus.release`; it cannot read, write or send it (ADR 0116).
- **Derived value**: a named value computed from state and sources, recomputed when they change.
- **Do not disturb**: the switch that sends new notifications to the history only; critical ones still show a toast (ADR 0103).
- **Effect**: a shader set with the property `effect`, which changes the painted picture of an element together with its children. Not a
  side effect, and not a paint, which fills only the element's own box.
- **Element**: a node of a UI tree, `Name { props, children }`.
- **Error node**: the place in a parsed program where the source could not be read. The rest is checked around it.
- **Execution backend**: what runs a checked program: the JIT (the product) or the interpreter (the oracle). Say
  "execution backend" where "backend" alone could also mean a service backend (real or fake) or a surface backend
  (Wayland or headless).
- **Facts**: what the program side keeps of each node beside the render tree: its values, bindings and handlers. The inspector
  reads the program's side of a node from them.
- **Fallback lock**: the plain password screen that Kachel brings and shows when the program of a *session lock* cannot be loaded or fails.
- **Film strip**: one picture with the frames of a recorded animation side by side, each with its time. Not "snapshot", which is one
  frame.
- **Flight mode**: the state in which a shell has switched Wi-Fi and Bluetooth off together, and knows what to switch on again.
- **Font fallback**: taking the characters that the chosen font does not have from a system font. Not the bundled font that stands in
  for an unknown font name.
- **Frame clock**: the one time base every running animation advances on; fake time when headless, the compositor's frame
  callbacks on Wayland. It ticks only while an animation runs.
- **Ghost**: a node the program no longer has and that is still shown while its `exiting` runs. It takes no input.
- **Grammar**: the tree-sitter description of the syntax, used by editors only. Not the *parser*, which is the compiler's.
- **External monitor**: a monitor connected by a cable, whose brightness the monitor itself keeps. A built-in display has a *backlight* instead.
- **Headless**: running or rendering a shell without a compositor, a GPU or the host's services, with fake services
  and offscreen surfaces; everything an agent needs works this way.
- **Icon theme**: the set of icon files by name and size that the freedesktop rules search, chosen by the user's GTK settings, else `hicolor`
  (ADR 0106). Not the *theme* of the shell, which is the colors.
- **Idle**: the user has given no input for a certain time and no program keeps the session awake. Not a shell *at rest*, which draws nothing.
- **Inherited value**: a text value (color, size, weight, `font`) that an element takes from its parent because it does not set
  it itself. Listed as `inherited` in the scene JSON.
- **Modifier**: a block of properties that replace an element's own values while a condition of the element holds: an
  interaction (`hover`, `pressed`) or a phase of its life (`starting` when it appears, `exiting` while it leaves). Not
  "state", which is the reactive cell, and not "variant", which means an enum variant.
- **Language server**: `kachel lsp`, which answers an editor's questions about the code. Not the *inspector*, which answers about a
  running shell, and not a *service*.
- **Menu** (of a tray item): the entries that a program offers for its tray icon, with submenus, checks and radio buttons; the program
  draws it, and the service reports the chosen entry (ADR 0105).
- **Microphone**: a device that programs record sound from (a PipeWire source), with its volume and whether it is the default. `kachel/audio`
  lists them. Not a *sound output*.
- **Monitor**: a connected display device with its maker, model, serial number and modes, also while it is turned off. Not an *output*,
  which is the area an active monitor shows.
- **Monitor profile**: the arrangement (which monitors are on, their modes, scales, transforms and positions) that a shell remembers for one
  set of connected monitors. Written by the program, not a part of Kachel.
- **Motion**: how a shown value glides to a new target, a spring or a curve with a duration, written after the value with `~`.
- **MPRIS player**: a media program on the session bus under `org.mpris.MediaPlayer2.*`; the shell lists each one, and one of them is
  current (ADR 0104).
- **Nine slices**: stretching an image so that its corners keep their size, its edges stretch along one axis and its middle along
  both; asked for with `slice`.
- **Notification**: a message that another program hands to the shell, with a title and possibly a text, a picture, an urgency and
  actions. Not a *toast*, which is how a shell shows one for a short time.
- **Oracle**: the interpreter in its role as the reference that the JIT's results are compared against.
- **OSD**: the short display of a value that has just changed, such as the volume. Not a *toast*, which shows a notification.
- **Output**: the area of the desktop that an active monitor shows, with a position, a size and a scale; bars and backgrounds belong to one.
  A monitor that is turned off has no output.
- **Package**: a directory of source files sharing one namespace; the unit of import.
- **Package state**: a `state` at the top level of a package. Every reader follows it; only its own package writes it.
- **Paint**: one entry of the stack that makes up an element's look: a fill, gradient, border, shadow, image or shader. Not
  "layer", which means the Wayland layer a surface sits on.
- **Paint stack**: the list of paints of an element, painted from the first (bottom) to the last (top).
- **Panel**: a layer-shell surface of the shell anchored to screen edges, opened and closed by state, which may take
  keyboard focus. Unlike a *bar*, it usually reserves no space.
- **Place**: one of the nine positions of a `Box`'s content box (`place = TopRight`) that a child takes out of the flow, moved by `x`
  and `y`. Not "placement", which is the side a popup opens on.
- **Face**: one font file of the project's `fonts/` with its family, weight and style, as `kachel-font` reads it. Not "font",
  which is the prop `font` and the family name it gives.
- **Picture**: an image read from a PNG, JPEG or WebP file and decoded for an `Image` paint, with its pixels as premultiplied
  RGBA8. Not
  "image", which is the word of the paint, and not "texture", which is the GPU's copy of a picture.
- **Pixel picture**: a picture made from raw pixels that a service received, shown by `Image` in place of a file (ADR 0106).
- **Popup**: a surface anchored to an element of another surface, shown while it is rendered and dismissed by a click
  outside it.
- **Project root**: the directory a project is run or checked from; non-standard import paths are relative to it.
- **Props**: the record of inputs a component receives; props with a default are optional.
- **Render thread**: the thread that owns the render tree, the surfaces and the GPU on a display. The other one is the *program
  thread*, which runs the program's code. Headless one thread does both in turns.
- **Render tree**: the retained tree of plain data that owns layout, motion, modifiers and hit testing of the surfaces. The
  program sets targets in it; it runs no program code.
- **Revision**: a number that changes when the structure of a shell's tree changes, so that a node path may name another node; an action that names an older revision is refused.
- **Role**: a color of a scheme named by its use (`primary`, `on_primary`, `surface`, `outline`), after Material 3. Not a color of
  `kachel/palette`, which is named by its hue.
- **Row variable**: the `| r` in a record type `{x: float | r}`, standing for "any further fields".
- **Scheme**: the Material 3 roles made from a picture or from one color, in a light and a dark form. A theme may use it.
- **Scope**: owns a component's state, derived values, opened sources and child scopes; releasing it releases them.
- **Polkit agent**: the part of a shell that gets the *administrator questions* of a session and hands them to the user. A session has one. Not the
  *secret agent*, which answers for networks.
- **Scroll**: an element that shows a part of its children along one axis, moved by the wheel and the touchpad. Its
  offset is the place it shows; the render side keeps it, and the program cannot read it (ADR 0100). Its bar is a thumb
  that can be dragged; the arrows, Page Up and Down, Home and End scroll the innermost `Scroll` of the focus, when no
  `on_key` takes the key.
- **Service**: the connection to one system component (niri, PipeWire, NetworkManager, MPRIS, a CLI tool, ...). It
  offers sources and actions; some services also act as a server (notification daemon, tray host). Built in, or written
  in the language (for example as a wrapper around a CLI tool).
- **Session lock**: the state in which the compositor shows only the surfaces of the locking program until the password is right. The *lock screen* is
  what that program shows.
- **Settings**: the choices of a user about their shell, kept by the program in a file of its own. Not a *theme*, and not the state of the machine.
- **Secret agent**: the part of a shell that a network service asks for a missing password, and that hands the question to the user. Not the agent of a
  Bluetooth pairing, and not a store of passwords.
- **Shell call**: running a function that a running shell offers, by `kachel call TARGET FUNCTION` (ADR 0111). Not a D-Bus call.
- **Shader**: a program for the GPU that gives the color of each pixel of an element, used as a paint or as an effect; written as a
  shader function or as a WGSL file.
- **Shader function**: a Kachel function that a `Shader` call names. It is an ordinary function that also stays inside the subset the
  GPU can run; there is no separate kind of declaration.
- **Sound output**: a device that plays sound, such as the speakers or an HDMI output (a PipeWire sink or a duplex node), with its volume, its mute and whether it is
  the default. `kachel/audio` lists them. Not an *output*, which is the area of a monitor.
- **Source**: a reactive value or event stream offered by a service (for example the list of niri workspaces); real or
  fake, recordable.
- **Spectrum**: how loud the sound that is playing is in each range of pitch, as a visualizer shows it. Not the volume, which the user sets.
- **State**: a reactive mutable cell owned by a scope.
- **Stream**: the sound that one program plays or records, with a volume of its own. Not a *source*, which is a reactive value.
- **Surface**: a Wayland surface of the shell (layer-shell bar or panel, popup, window, session-lock surface).
- **Toast**: the short-lived display of a *notification* on the screen. When it goes, the notification may stay in the history.
- **Tray**: the icons that running programs offer to the shell, each with its clicks, its tooltip and often a menu. Not the part of a bar
  that shows them.
- **TextField**: one line of text the user edits. Its text is the program's (`text`, `on_change`); its cursor and offset are the render side's (ADR 0101).
- **System settings**: the choices about the machine that its system services keep, such as networks, paired devices, power profiles and the time
  zone; a shell shows and changes them through *services*. Not the *settings*, which are about the shell itself.
- **Theme**: the colors a shell shows at a time, named by their use; written by the program, not a part of Kachel. Not a "palette", which
  is a collection of colors without a use.
- **Wallpaper**: the picture shown behind all windows of an output, by the shell or by another program. Not the surface it is shown on.
- **Window**: a surface that the compositor manages like the window of any other application, with a title and an app id. Not a *panel*,
  which the shell places itself. The windows that niri lists belong to all applications.
