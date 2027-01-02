# usage

| Old case | What it checked | New case | Covered by |
|---|---|---|---|
| unknown_subcommand | `kachel chek main.kl` with a misspelled subcommand: stderr is `error[E0024]: malformed command line` followed by the full usage text listing every subcommand, exit 2; no stdout. | usage/unknown_subcommand | the case itself, unchanged |
