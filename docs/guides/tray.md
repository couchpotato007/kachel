# Tray

`kachel/tray` is the tray of the shell: the items of running programs, the StatusNotifierItems of the session bus (ADR
0105). It offers each item with its icon, title and tooltip, and sends the clicks and the wheel back to the program. It
draws nothing: a tray is program code (ADR 0089), as a toast is (`kachel doc guide notifications`).

## Starting the tray

`start()` is an action: call it in `main`. It owns `org.kde.StatusNotifierWatcher`, and serves the watcher's interface
at `/StatusNotifierWatcher`: programs register their items with it, and it tells the bus when an item comes or goes. It
owns `org.kde.StatusNotifierHost-kachel` as the host. When another program is the watcher already, the shell waits in
the queue of the bus for the name: it is a host only, it reads the items of that watcher and follows its signals, and it
takes the name over when the other program lets it go, with the items that it has. A hot reload runs `start()` again:
the items are kept, and each is read again.

At the start, the shell also takes in the names on the bus that are items (`org.kde.StatusNotifierItem-*`), so a program
that registered before the shell started is found by its name alone.

## The items

`items()` is a source: the items that have answered, in the order they came. Each is an `Item`:

- `id`: `OWNER PATH`, the unique name of the program and its object path, with a space between. It is the key of a `for`
  and the argument of the actions below;
- `app`, `title`: the application id and the title, cut to 200 characters;
- `tooltip_title`, `tooltip_text`: the tooltip; its text is the plain text of `kachel/markup`, as the body of a
  notification is (tags removed, `<br>` a line break, entities decoded), cut to 4000 characters;
- `status`: `Passive`, `Active` or `Attention`. A passive item is in the list too: the program decides whether to show
  it;
- `icon`, `icon_dir`: the icon name or path, and the directory of the theme that the item names;
- `picture`: the pixels that the item sends, as an `Option[Bytes]` for `Image`: the smallest pixmap with both sides at
  least 48 px, else the largest one;
- `menu`, `only_menu`: the object path of its menu, and whether the item has only its menu.

With `Attention`, `icon` and `picture` are the attention ones when the item gives them, else the normal ones. With an
attention picture and no attention name, `icon` is empty, so that a program which shows the file first shows the
picture.

A property that is missing, or of the wrong type, is as if it were empty, and an item is never a panic. A read that
fails is tried again 500 ms later, at most three times in all. After the last try, an error that says that the owner is
gone (`ServiceUnknown`, `NameHasNoOwner`, `Disconnected`) takes the item away; any other error keeps what the item
showed, and an item that never showed anything stays unlisted. At most 100 items are registered.

`file(item, size, scale)` is the file of the icon: a path is given as it is; a name is looked up in the theme directory
of the item with `kachel/icons` (`kachel doc guide icons`), so it is `None` when the file is not found. Draw `picture`
when there is no file.

## Clicks and the wheel

- `activate(id)` is the left click; `secondary(id)` the middle click; `context_menu(id)` the right click. An item that
  has only its menu opens the menu at the left click too (`open_menu`, see below). An item that does not answer
  `Activate` (its `UnknownMethod`) gets its menu opened when it has one, else `ContextMenu`.
- `scroll(id, dx, dy)` is the wheel, with the way of `on_wheel` (positive is down and to the right, in px). A notch is
  48 px and is one `Scroll` of 120. What is not a whole notch is kept for the next wheel of the same item and direction.

A click first asks the compositor for an activation token (ADR 0103, point 5). When it gives one, the item gets it with
`ProvideXdgActivationToken` before the call, without a wait for its answer. A click or a wheel without a token (the
wheel has none) sends only the call.

```kachel check
import "kachel/shell"
import "kachel/tray"

-- One item: a left click activates it, a middle click is its secondary action, a right click opens its menu, and the
-- wheel scrolls it.
component Entry({it}: {it: tray.Item})
  Text {
    text = it.title,
    on_click = fn() tray.activate(it.id) end,
    on_middle_click = fn() tray.secondary(it.id) end,
    on_right_click = fn() tray.context_menu(it.id) end,
    on_wheel = fn(w) tray.scroll(it.id, w.dx, w.dy) end,
  }
end

component Tray()
  Row { gap = 6px,
    for it in tray.items() key it.id do
      Entry { it = it },
    end,
  }
end

pub fn main()
  tray.start()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Tray {})
end
```

## Menus

The menu of an item is data (ADR 0105, #272): `menu()` is the open menu, and the program draws it. Its actions are these:

- `open_menu(id)` opens the menu of the item. Another open menu is closed first, and the same item while its menu is open
  does nothing. An item without a menu gets its `ContextMenu` instead, as `context_menu` sends it.
- `menu()` is the open `Menu`, `{item, entries}`, with the top entries, once it has at least one entry. It is `None`
  while no menu is open, or while nothing is shown yet. `item` is the id of the item.
- `open_submenu(entry)` asks the menu for the entries of the submenu `entry`, and `entries(entry)` gives them once they
  are read (`[]` before, and for an entry that is no submenu). `close_submenu(entry)` closes it.
- `choose(entry)` chooses an entry: the menu closes at once, and the item gets the entry with the activation token. Nothing
  happens for an unknown entry, a disabled one, a separator or a submenu.
- `close_menu()` closes the open menu, and the item is told with its `closed` event. Nothing happens when none is open.

An `Entry` has `id` (what the actions take), `kind` (`Normal`, `Separator` or `Submenu`), `label` (without the mnemonic),
`icon`, `picture` (64 px, or `None`), `enabled` and `mark` (`Unmarked`, `Check(on)` or `Radio(on)`).

Only one menu is open at a time. It is closed when its item leaves the bus, when a reload runs `start()` again, and when
its layout has no entries any more after it showed some. A menu with no entries is not shown, and it is closed 2 s after it
opened. A menu whose layout does not come within those 2 s is closed, and an answer that comes later opens nothing. A
change of the layout while the menu is open is read again, and changes that come during a read are read once more, as one
read. The limits are 1000 entries in all, 8 levels, 200 characters of a label and 4096 characters of an icon name; an
entry beyond them is left out.

```kachel check
import "kachel/shell"
import "kachel/tray"
import "std/option"

-- The open menu as a column of its entries: a click chooses the entry, which closes the menu.
component Entries({entries}: {entries: [tray.Entry]})
  Column {
    for e in entries key e.id do
      Text {text = e.label, on_click = fn() tray.choose(e.id) end},
    end,
  }
end

-- A button that opens the menu of one item, and beneath it the entries of the open menu.
component Bar()
  Column {
    Text {text = "Menu", on_click = fn() tray.open_menu(":1.5 /StatusNotifierItem") end},
    Entries {entries = option.unwrap_or(option.map(tray.menu(), fn(m) m.entries end), [])},
  }
end

pub fn main()
  tray.start()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
```

## The sample bar

The sample bar shows the tray: `examples/bar/tray.kl` is the component `Tray` (a button per item that is not passive,
with its icon or its letter, the attention dot, the tooltip, and the clicks and the wheel of this guide). It is left of the
bell and is in the row only while it has an item.

A right click opens the item's menu (`tray.open_menu`), and a left click on an item that has only its menu opens it too;
a click on an item with an `Activate` sends that call instead. The menu is a popup under its button: rows of 26 px, a
column for check and radio marks, a separator, an arrow for a submenu, and a disabled entry at half opacity. The keys
go to the menu while it is open: Down and Up move the selection, Right opens a submenu, Left closes one, Return or a
click chooses an entry, and Escape closes the menu level by level. Hovering a submenu row opens it after 200 ms. One
menu is open at a time, on one output: a menu of another output does not show, and a click elsewhere closes it.

The selection is held by the entry: it stays when the item changes its layout, and nothing is selected once the entry is
gone. A selected row that the list has scrolled out of view is not brought back, as Kachel has no scroll position to set.

## What is not in it yet

- `OverlayIcon*` and `AttentionMovieName` are not read: an overlay icon is not drawn, and an attention movie is not
  played.
- The old X11 icons (XEmbed) are not offered (ADR 0105, point 3).
- The items of another watcher are read from its list at the start and at each of its signals. An item that it reports
  as gone (its `StatusNotifierItemUnregistered`) or whose program leaves the bus is removed.
