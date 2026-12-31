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
