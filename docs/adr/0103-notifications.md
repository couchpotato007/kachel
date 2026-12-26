# 0103: `kachel/notifications`, the notification service of the shell

Date: 2026-12-26 · Status: accepted (decided by the user in the M13 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
Programs hand their notifications to whoever owns `org.freedesktop.Notifications`. Replacing, expiring and reporting back follow a
protocol that every shell would write again.

## Decision
1. **The service does the protocol and the logic**, in Kachel on `kachel/dbus`: it accepts notifications, replaces one with the same id,
   lets them expire, and reports closing and chosen actions. **Toasts are program code** (ADR 0089 as amended).
2. **Defaults, all changeable:** a notification without a time of its own goes after 5 seconds, a critical one stays. The history has the
   last 100 and is not written to disk. "Do not disturb" sends new ones to the history only, except critical ones.
3. **Contents:** title, text, icon or picture, urgency, action buttons and a progress value.
4. **Not in M13:** an answer field, sounds, and markup. The service says that it has no markup, and removes it when it comes anyway.
5. **A click brings the program to the front.** The shell asks the compositor for an activation token at the click and hands it to the
   program before the action. This is done by the service, and the tray does the same (ADR 0105).

## Details (proposed by Claude, for review)
- A program can hold the expiry of a notification, for example while the pointer is on its toast.
- The token comes from `xdg_activation_v1` with the serial of the click and goes out as the signal `ActivationToken` before
  `ActionInvoked`. Whether niri accepts it from a surface without keyboard focus is checked in an early ticket; if it does not, the result
  is recorded here. Without a token the action is sent all the same.
- The default action (`default`) is that of the toast itself and is not listed as a button.
- Expiring takes a notification off the screen and leaves it in the history. Closing by the program that sent it removes it from both.
- Pictures are kept scaled down, so that a full history stays small.
- Title and text come from other programs: they are shown as text and never run.
