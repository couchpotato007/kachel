# Media

`kachel/media` is the media players of the session: the programs that offer themselves on the session bus as
`org.mpris.MediaPlayer2.*` (ADR 0104). It lists them with their track and their controls, follows the place in the
track, sends the actions back to the player, and gives the cover of its track as a file. It draws nothing: a bar or a
card is program code (ADR 0089).

## Starting the media

`start()` is an action: call it in `main`. It takes in the players that are on the bus, and follows the names that come
and go, the changes of the players and their seeks. A hot reload runs `start()` again: each player is listed once, and
the players are read again.

## The players

`players()` lists the players in the order they came. A `Player` has the bus name in `id`, its `name` (the identity the
player gives, else the end of its bus name), its `title`, `artist` (joined with ", ") and `album` (empty when missing),
its `length` (`None` when there is none), its `playback` (`Playing`, `Paused` or `Stopped`), and the marks `can_toggle`,
`can_next`, `can_previous` and `can_seek`. The player `org.mpris.MediaPlayer2.playerctld` is not listed: it repeats
another player. A player that leaves the bus leaves the list. A player whose first read fails is not listed until
its next signal, and at most 32 players are listed.

`current()` is the player that the shell shows: a playing one comes before any that is not; among the playing ones the
one that started playing last; among the others the one that stopped playing last. A player that never played comes
last, in the order of the list. When the current one pauses or stops while another plays, the other takes its place.

## The place in the track

`position(id)` is the place in the track, as a `Duration`, or `None` when the player gives none. While the player plays,
the place moves on with the clock (on a grid of 500 ms); a paused or stopped player stands still. Nothing is read on a
timer while nothing reads the place, so a bar that does not show it stays idle.

## The covers

`cover(id)` is the picture of the track of a player, as the path of a file that `Image` takes, or `None`. It is `None`
while the picture loads, when its load failed, and when the player has no cover. The address is the `mpris:artUrl` of
the track, and it is read with the other metadata. Nothing is loaded before something reads `cover`, and only the
program that shows the cover reads it.

- A `file://` address (an empty host or `localhost`, a percent-encoded path) gives its file at once, when the file
  exists.
- An `https` address is loaded by a thread of the program, one address after the other, the newest request first; at
  most 16 wait. The same address is loaded once. A load that failed is tried again when a binding asks for it again,
  but no sooner than 60 s after the failure.
- An `http` address is refused with a warning (W0024, "not https"); any other address is `None` without a warning.

The load of an `https` address follows the redirects of the server, at most 3, and each target must be `https` again. It
takes at most 10 s for the whole load, redirects included (from the first request to the last byte), and the body is at
most 4 MiB, counted while it is read. The answer must be 200. The bytes must be a PNG or a JPEG that the picture decoder
reads; SVG and other formats are refused. The largest side of a picture is 4096 pixels: a header with a larger size is
refused before any pixel is made (W0024, "the largest side is 4096"), for a fetched file and a cached one alike. The
request has no cookies and no referrer, the user agent is `kachel`, and an address with a user or a password is refused.
The certificates are the bundled web roots.

The pictures are kept in `$XDG_CACHE_HOME/kachel/covers` (else `~/.cache/kachel/covers`), in a directory that only the
user can read. A hit makes no connection. At most 200 files and 64 MiB are kept: the files used longest ago are deleted
first, and a use renews a file's time. Only files whose names have the cache's pattern (32 hex digits and `.png` or
`.jpg`) are ever deleted. A cached file that no longer decodes is loaded again. A load writes a temporary file with the
process id in its name (`NAME.PID.part`); a temporary file of ours older than an hour is deleted, and the others are not
touched.

A warning (W0024) names the address and the reason, once for each address in a run, and the run goes on. A headless run
(`kachel run --headless`, a fake clock) loads nothing from the web and gives no warning for the web addresses. A fake
D-Bus file can give the pictures of its addresses: `"covers": {"https://...": "file.png"}` (relative to the file), where
`{"fail": "too large"}` is a failed load that shows its warning, and an event `{"after_ms": 500, "cover": {"url":
"https://...", "file": "late.png"}}` is a picture that arrives late. An address that is not in the file stays loading.

## The actions

`toggle(id)`, `next(id)` and `previous(id)` send the player its call, and `seek(id, to)` goes to the place `to` of the
track. An action whose mark is false does nothing, and so does an action for an id that is not listed. A seek uses the
track id of the player when it has one; without one it seeks by the difference to the place.

```kachel check
import "kachel/media"
import "std/option"

-- The title of the current player, or a text when none plays.
fn now_playing(): string
  match media.current()
    Some(p) => p.title
    None => "nothing playing"
  end
end

-- Plays or pauses the current player, when there is one.
fn toggle_current(): ()
  match media.current()
    Some(p) => media.toggle(p.id)
    None => ()
  end
end
```
