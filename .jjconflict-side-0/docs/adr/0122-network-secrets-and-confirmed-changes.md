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

## Built (#326)
Status: proposed (decided by Claude, for review).
- **The permission that NetworkManager's checkpoints need (facts of NetworkManager 1.58.1: its polkit policy, `nm-checkpoint.c` and its
  introspection files).** `org.freedesktop.NetworkManager.checkpoint-rollback` is `auth_admin_keep` for any user, for inactive and for
  active sessions: a normal user needs an administrator, and all four Checkpoint methods ask for it. A polkit rule of the system may allow
  it: NixOS does so for the group `networkmanager`, which is not verified here. `GetPermissions` gives `yes`, `auth` or `no` under that name.
  The package uses a checkpoint only with `yes`. With `auth` it would ask for a password to undo a change, and with `no` it cannot use one.
- **The calls.** `CheckpointCreate(ao devices, u 15, u 0)` before the settings are read and written, for the adapters on which the connection
  is active; a refused create falls back to the way without. `CheckpointDestroy` keeps the change, `CheckpointRollback` takes it back. A
  checkpoint with a timeout rolls back by itself in NetworkManager, so at 0 the package sends nothing. A create fails for a device that has a
  checkpoint already: the package does not overlap trials. Then `Device.Reapply(a{sa{sv}} {}, t 0, u 0)` on each adapter, and where it refuses,
  `ActivateConnection(connection, device, "/")`.
- **Without a checkpoint** the old raw settings (`GetSettings`, which holds no secrets; `Update` keeps the stored ones) are kept in the state
  before `Update`, and written back with `Update` and applied again when the trial ends or is taken back. Its state, before or after the
  `Update`, is what `start` needs after a reload.
- **Decided by Claude:**
  - A profile without a change, or a connection that is not active on any adapter, is `save_profile` (a read, the stamp check, no `Update`).
  - A second trial, of any connection, is `Canceled`; a save of the same connection during a trial is `Canceled`. The checks are shared
    with `save_profile` (`save_refused`).
  - The countdown starts at `CheckpointCreate` (with a checkpoint, also while the change is applied) or after the apply (without one). It is
    one `time.after` a second; a tick of an older arming does nothing. At 0 a change still being applied ends with a problem; a running one
    without a checkpoint is written back; with a checkpoint NetworkManager rolls back by itself, so nothing is sent.
  - A reload during a trial: a trial that runs goes on with its countdown. With a checkpoint, one that was being applied is rolled back, and
    one that was being kept or taken back is only ended (nothing is sent). Without one, a trial that was applying or ending is undone, and
    one that runs goes on. The recovery calls NetworkManager by its name and does not
    wait for its properties: waiting ran it a second time after a take back in between. `trial_gone` runs when
    NetworkManager leaves (`presence_changed(false)`), so a reload is not a leaving.
  - NetworkManager leaving during a trial ends it. Without a checkpoint the new settings stay and `trial_problem` says so; they are not
    written back when NetworkManager returns (its paths may be numbered anew).
  - The package follows the active connection of each adapter itself (`trial_inputs`). While one is unread, `try_profile` is `Missing`: a save
    without a trial would not go back.
  - An `Update` that NetworkManager does not answer may still change the connection, so it is undone; a refused one only destroys the checkpoint.
  - `CheckpointRollback` answers a result per device; 0 is rolled back, any other result is a failed way back (`trial_problem`).
  - A failed apply is undone before the callback gets the problem; a failed way back, also of that undo, is kept in `trial_problem` until the
    next trial.
  - Every answer of a call of a trial (`updated_try`, `applied_new`, `abort_try`, keep, take back, undo) is guarded by the trial's token: an
    answer that comes after its trial has ended changes nothing.
  - The bar shows the strip while a trial is open or a problem text exists, clears its note when a new Apply starts and when the page is
    left, and re-reads the DNS line of the connection when a trial ends (so the next Apply is not refused as changed).
- **Tests:** `run/network_trial` (checkpoint `yes`) and `run/network_trial_auth` (`auth`: no checkpoint, `Reapply` refused, then
  `ActivateConnection`) on the fake, the call order checked by hand in the fake's log (`--fake-log`); the case itself asserts the answers.
  `inspect/bar_network_trial` is the bar's Apply, the strip, Keep / Take back, and the DNS line after a take back. `crates/kachel-cli/tests/network.rs`
  (the fake NetworkManager): the call order with `yes` and with `auth`, an `Update` refused, a refused `Reapply` and `ActivateConnection`, a
  rollback that does not roll back, a way back that fails after a refused apply, a second trial and a save during a trial.
  `crates/kachel-cli/tests/network_agent.rs` (private bus): a reload during a trial with a checkpoint (keep destroys it), a reload during one
  without (take back writes the old settings), and a shell killed during one with a checkpoint (nothing sent after the kill),
  a reload while a change is being applied (both kinds), and an `Update` that is answered too late.
- **Not done:** the `Update` refused by NetworkManager in the golden bar case (it is tested in `network.rs`).

## Built (#329): the secrets of a save

A save of a WireGuard connection (`save_wireguard`) reads the stored secrets with `GetSecrets` and sends them in its `Update`, with the
change: the private key and each peer's preshared key, found again by the peer's public key. It does not rely on NetworkManager to keep
secrets that an `Update` leaves out. An empty secret in the record keeps the stored one; a secret that is given is stored with its flags
at 0. The secrets are in no output, no problem text and no state beyond the typed field: `read_wireguard` gives the record with empty
secrets. The check is in the fake log of `crates/kachel-cli/tests/network_vpn.rs`, not in a golden output.
Status: proposed (decided by Claude, for review).
