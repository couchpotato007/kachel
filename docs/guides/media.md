# Media

`kachel/media` is the media players of the session: the programs that offer themselves on the session bus as
`org.mpris.MediaPlayer2.*` (ADR 0104). It lists them with their track and their controls, follows the place in the
track, and sends the actions back to the player. It draws nothing: a bar or a card is program code (ADR 0089). The
covers of the players are not read yet (#274).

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
