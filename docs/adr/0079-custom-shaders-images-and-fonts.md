# 0079: Custom shaders, images and fonts

Date: 2026-12-22 · Status: accepted (decided by the user in the M6 grilling session). To be implemented in M7; the details are
fixed in the M7 spec.

## Context
The user wants no limits to the look of a shell: with shader support a user can draw anything. A look such as Windows XP also
needs images and its own fonts; Kachel has no images and only the bundled DejaVu Sans.

## Decision
1. **Shaders are WGSL files** of the project, checked when the program is checked, with errors as ordinary diagnostics, and hot
   reloaded.
2. **As a paint:** `Shader("gloss.wgsl", {strength = 0.5})` fills the element's box like any other paint of the stack.
3. **As an effect:** the property `effect = Shader("dissolve.wgsl", {amount = 0.3})` changes the painted content of an element
   and its children. Only an element with `effect` pays for the extra pass.
4. **A shader that reads the time** keeps its surface drawing, but only while it is visible.
5. **Images:** `Image("start.png", {slice = 6px})` is a paint; PNG and SVG, stretched as nine slices with `slice`.
6. **Fonts:** `font = "Name"` is looked up in the project first and then among the system fonts. Headless only the project's
   and the bundled fonts count, so that pictures are the same everywhere. A missing font is a warning, and the bundled one is
   used.
7. **Unused features cost nothing:** pipelines, decoders and font files are loaded at first use.
8. **Shaders written in Kachel come later.** The compiler would translate a subset of the language to WGSL, with the same types
   and diagnostics. The call `Shader(...)` is designed so that they fit without a change of syntax.
9. **Glass comes later.** A client cannot read what is behind its surface without help from the compositor.

## Alternatives
- Shaders in Kachel at once: a compiler part of its own before anybody can write the first shader.
- Only built-in effects: every new look would wait for Kachel.

## Consequences
- A shader with an endless loop can hang the GPU; validation does not catch this.
- PNG goldens of shaders are exact on the pinned lavapipe only, as all PNG goldens are.
