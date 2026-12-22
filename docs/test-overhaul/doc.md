# doc

| Old case | What it checked | New case | Covered by |
|---|---|---|---|
| guide_motion | `doc guide motion` prints the motion guide as text: the `~` operator, a table of `Motion` kinds, hover and pressed blocks, paint stacks, enter and exit, a section citing #124, and the frame clock. Six `kachel check` examples and one expecting E0327. Exit 0. |  |  |
| guide_motion_json | `doc guide motion --json` gives the same guide as one JSON object with `name` `motion`, a `summary` sentence and the full `text` with its newlines escaped. Stdout 9575 bytes. Checks the JSON wrapper of a guide. Differs from guide_motion only by the flag. |  |  |
| guides | `doc guides` lists the six guide names with one-line summaries in a fixed order: styles, motion, surfaces, services, inspector and tools. Text form, exit 0. The names are the valid arguments of `doc guide`. |  |  |
| guides_json | `doc guides --json` gives the same six guide names and summaries as a JSON object with a `guides` array of `name` and `summary` pairs. Exit 0. Differs from guides only by the flag. |  |  |
| list | `doc` with no argument lists every documented package, with a summary each: `kachel/niri`, `kachel/palette`, `kachel/shell`, the `std/` packages from array to time, and the prelude with its enum names. Text form, exit 0. |  |  |
| list_json | `doc --json` lists the same packages as JSON, a `packages` array with `name` and `summary` for each. Exit 0. Differs from doc/list only by the flag. |  |  |
| palette | `doc kachel/palette` prints the package header and then 245 `let` constants of type `Color`, each with a doc line such as `Slate 50 of the Tailwind v3 palette`, ending with `transparent` as `#00000000`. Exit 0. Checks a package made of constants. |  |  |
| std_proc | `doc std/proc` prints the package summary, the error text forms, the types `Options` and `Output`, and the functions `defaults`, `run`, `spawn` and `lines` with their signatures, the status rule and the panic code E0512. Exit 0. |  |  |
| std_proc_json | `doc --json std/proc` gives the package as JSON with `package`, `doc` and an `items` list of `defaults`, `run`, `spawn` and `lines`, each with its type and source span. Exit 0. Differs from doc/std_proc only by the flag. |  |  |
| std_proc_spawn | `doc std/proc.spawn` prints one item: the signature of `spawn` with its callback, its description as an action, and the E0510 rule against use in a binding or `derived` value. Text form, exit 0. Checks documenting a single item. |  |  |
| std_proc_spawn_json | `doc --json std/proc.spawn` gives the single item as JSON with `package` `std/proc`, `kind` `fn`, `visibility` `pub`, the type `fn([string], Options, fn(Result[Output, string]) -> ()) -> ()` and its source span. Exit 0. Differs from doc/std_proc_spawn only by the flag. |  |  |
| unknown_guide | `doc guide motions`, a misspelt guide name: stdout is E0031 `no such guide for kachel doc` at `motions:1:1`, with a note listing the six valid guide names; exit 1. Checks the error for an unknown guide. |  |  |
| unknown_guide_json | `doc guide motions --json` gives the E0031 error as a JSON diagnostic with `file` `motions`, span 1:1 and the list of valid guides in `notes`; exit 1. Differs from doc/unknown_guide only by the flag. |  |  |
| unknown_item | `doc std/proc.nope`, an item that does not exist in a real package: stdout is E0027 `no such package or item for kachel doc` at `std/proc.nope:1:1`; exit 1. Checks that a missing item in a real package gives the same error as a missing package. |  |  |
| unknown_package | `doc std/nope`, a package that does not exist: stdout is E0027 `no such package or item for kachel doc` at `std/nope:1:1`; exit 1. Checks the error for an unknown package name. |  |  |
| unknown_package_json | `doc --json std/nope` gives the E0027 error of unknown_package as a JSON diagnostic with `file` `std/nope`, span 1:1 and empty `notes`; exit 1. Differs from doc/unknown_package only by the flag. |  |  |
