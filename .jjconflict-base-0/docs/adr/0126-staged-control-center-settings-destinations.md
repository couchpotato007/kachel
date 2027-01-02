# 0126: Control-center settings destinations arrive in stages

Date: 2027-01-02 · Status: proposed (decided by Claude, for review)

## Context

M18 builds the control center before several of the settings pages that its tiles link to. The control-center ticket (#368) precedes the network, Bluetooth and sound tickets (#369–#371); more system pages arrive in later M18 tickets. A tile already has a stable destination name, but the settings registry may not contain that page yet.

Without a staged rule, #368 cannot meet its "more…" acceptance criterion until later tickets land, while those tickets are blocked by #368.

## Decision

A control-center tile names its settings destination by the page's stable name. When that page is registered, "more…" opens it. Until then, the action falls back to the first available settings page. Do not add placeholder pages solely to satisfy an earlier ticket; the later page ticket registers the destination and its real content.

The milestone's final integrated validation must check that each destination opens the correct page once that page exists. The fallback is an interim behavior for stages where the destination has not been built yet.

## Consequences

- The control center can be integrated and its ticket completed before all system settings pages exist.
- Later tickets can add pages without changing the control-center tile contract, provided they use the existing destination name.
- Stage reviews distinguish an unavailable future destination from a wrong route to an already-available page.
