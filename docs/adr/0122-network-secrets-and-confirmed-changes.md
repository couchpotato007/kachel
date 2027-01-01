# 0122: Network secrets are asked for by an agent, and risky changes are confirmed

Date: 2026-12-31 · Status: accepted (decided by the user in the M16 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
NetworkManager asks a *secret agent* when a connection lacks a password: for a VPN, an enterprise network or a changed key. Without one the
connection just fails (`docs/guides/network.md`, "What it does not do"). And a shell that can change addresses and routes can cut the user off.

## Decision
1. **`kachel/network` is a secret agent.** It hands each question to the program, which draws the dialog and answers or refuses.
2. **Kachel never stores a secret.** The user chooses between "save", where NetworkManager keeps it, and "ask every time".
3. **Secrets are secret text** (ADR 0119): in no answer of the inspector, no print and no log of a real run.
4. **A change of address, DNS or routes on an active connection is undone after 15 seconds** unless the user confirms it, as an arrangement
   of monitors is (ADR 0095).
5. **Removing, forgetting and ending a process ask first.** Flight mode and switching Bluetooth off warn only while a Bluetooth mouse or
   keyboard is connected.

## Details (proposed by Claude, for review)
- The agent is registered while the program offers a handler for questions. Without a handler NetworkManager uses another agent, or none.
- An open question ends when NetworkManager cancels it, when the program refuses it, and at a hot reload, which refuses it.
- For the undo NetworkManager's checkpoints are preferred, since they also work when the shell ends. Where the system does not allow them
  without an administrator, the package keeps the old settings and applies them again; then a shell that ends within the 15 seconds leaves the new
  ones. The ticket checks which permission a normal user has, and records it here.
- A secret that belongs to another agent's store (a keyring) is asked for each time.

## Alternatives
- **Only the password line of M15:** covers a new Wi-Fi, but no VPN and no enterprise network.
- **A store of our own or the Secret Service:** one more place that holds passwords, without a need.

## Built (#324)
Status: proposed (decided by Claude, for review).
- **The agent is `kachel/network`'s own, and it answers only what a dialog can answer.** `on_question(f)` registers `kachel.network` as the secret agent; the questions
  are WPA-PSK and SAE `psk`, 802.1X `password` and `private-key-password` (not LEAP), and VPN secrets. WEP and other settings get `NoSecrets`, so NetworkManager asks the next agent.
  A question with no interaction allowed, and a question of a join of this package, get `NoSecrets` without a call of `f`.
- **Facts of NetworkManager 1.48.0 that the design rests on.** Its `Update` of a connection drops a question of that connection while its activation runs, so a flag is changed only
  after the activation (state 2). NetworkManager waits 120 s for an answer and does not cancel it, so the agent ends the question at 115 s itself. A flag of 0 makes NetworkManager
  store the answered secret, 2 asks each time; the flag of `psk` is `psk-flags`, of a VPN `<name>-flags` in `data`. Its agent list holds an agent from the request on, so a refused registration
  is undone with `Unregister` and sent once more (a second refusal is final). NetworkManager numbers its settings paths anew after a restart, so the notes of a choice end when it leaves.
- **Secrets never leave the arguments of `answer`.** No state, problem, issue, note or print holds one; the inspector's tree, state and log of a run with a secret are checked (`network_agent`,
  `no_secret_is_in_the_output_the_errors_or_the_inspector`). A `TextField` with `secret = true` shows dots only.
- **Save or ask each time is a flag, set after the activation.** "Ask every time" is known to be weaker until then: NetworkManager holds the secret in its store while the connection
  is not active. This is written in the guide.
- **The handler is not kept in a state.** A state that holds a function makes a reload wait for the compiler (ADR 0110, point 2), and the handler is always there. `on_question` gives it
  to `shell.on_change` over the id of the open question, and a state keeps only its number. So the handler runs after the handler that ended the last question. Found by
  `a_reload_compiles_only_what_the_edit_changes` (`hot_reload`), which the sample bar failed. An open question still has that cost, as in `kachel/bluetooth`.
- **A restart of NetworkManager is seen by the bus signal too** (`NameOwnerChanged`). A restart between two ticks shows no change of `present()`, and the agent stayed unregistered until
  the next reload; the notes of a choice stayed as well, for paths that NetworkManager had numbered anew. Test: `the_agent_is_registered_again_after_a_quick_restart_of_networkmanager`.
- **The bar's dialog is a panel question, not a window.** The question opens the control center on its network page (or goes to that page); closing the panel, leaving the page or Escape refuses
  it; the typed values go when a question ends. No new diagnostic code: refusals are texts of `Problem`.
