# Glossary

- **Action**: an operation a service offers, such as focusing a workspace or setting a volume.
- **Animated binding**: a value wrapped in `motion.spring` or `motion.tween` (`kachel/motion`), at an element prop or a
  style utility argument, whose shown value glides to each new target over time instead of jumping. For geometry and
  values the program drives; changes of style values glide through a *transition*.
- **Binding**: a property expression in an element that reads state, a derived value or a source; re-evaluated when
  a dependency changes. Only this meaning: the connection to a system component is a *service*, not a binding.
- **Component**: a named, reusable piece of UI that takes props and produces an element tree, with its own scope.
- **Computed style**: the values an element uses after its utilities are folded in order (padding, margin, gap,
  background, color), with the old style props as the start values; what layout and paint read, and what the scene
  JSON shows under `computed` (ADR 0033).
- **Constraint**: one of the built-in, closed set `num eq ord hash show serde` on a type variable. Not user-extensible.
- **Derived value**: a named value computed from state and sources, recomputed when they change.
- **Element**: a node of a UI tree, `Name { props, children }`.
- **Execution backend**: what runs a checked program: the JIT (the product) or the interpreter (the oracle). Say
  "execution backend" where "backend" alone could also mean a service backend (real or fake) or a surface backend
  (Wayland or headless).
- **Frame clock**: the one time base every running animation advances on; fake time when headless, the compositor's frame
  callbacks on Wayland. It ticks only while an animation runs.
- **Headless**: running or rendering a shell without a compositor, a GPU or the host's services, with fake services
  and offscreen surfaces; everything an agent needs works this way.
- **Inherited value**: a computed value a child takes from its parent: the text color, text size or font weight, when
  the parent's value came from a utility (its own or one it inherited). Listed as `inherited` in the scene JSON (ADR 0033).
- **Modifier**: a style wrapper that applies its utilities only while the element is in a state: an interaction
  state (`hover(...)`, `pressed(...)`) or a lifecycle state (`starting(...)` when it appears, `exiting(...)` while it
  leaves). Not "variant", which means an enum variant.
- **Oracle**: the interpreter in its role as the reference that the JIT's results are compared against.
- **Package**: a directory of source files sharing one namespace; the unit of import.
- **Panel**: a layer-shell surface of the shell anchored to screen edges, opened and closed by state, which may take
  keyboard focus. Unlike a *bar*, it usually reserves no space.
- **Popup**: a surface anchored to an element of another surface, shown while it is rendered and dismissed by a click
  outside it.
- **Project root**: the directory a project is run or checked from; non-standard import paths are relative to it.
- **Props**: the record of inputs a component receives; props with a default are optional.
- **Revision**: a number that changes when the structure of a shell's tree changes, so that a node path may name another node; an action that names an older revision is refused.
- **Row variable**: the `| r` in a record type `{x: float | r}`, standing for "any further fields".
- **Scope**: owns a component's state, derived values, opened sources and child scopes; releasing it releases them.
- **Service**: the connection to one system component (niri, PipeWire, NetworkManager, MPRIS, a CLI tool, ...). It
  offers sources and actions; some services also act as a server (notification daemon, tray host). Built in, or written
  in the language (for example as a wrapper around a CLI tool).
- **Source**: a reactive value or event stream offered by a service (for example the list of niri workspaces); real or
  fake, recordable.
- **State**: a reactive mutable cell owned by a scope.
- **Style**: the list of utilities an element takes in its `style` property; later utilities win over earlier ones.
- **Surface**: a Wayland surface of the shell (layer-shell bar or panel, popup, session-lock surface).
- **Token**: a named design value of the built-in scales (a spacing step, a palette color such as `slate_800`, a radius
  step), used instead of free numbers.
- **Transition**: the gliding of an element's computed style values to their new values when they change, as its
  transition utilities (property group, duration, easing) say. Not an *animated binding*.
- **Utility**: one typed styling value, such as `p(2)` or `bg(slate_800)`, named after its Tailwind counterpart.
