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
  has only its menu opens the menu at the left click too. An item that does not answer `Activate` (its `UnknownMethod`)
  gets `ContextMenu` instead.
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

## The sample bar

The sample bar shows the tray: `examples/bar/tray.kl` is the component `Tray` (a button per item that is not passive,
with its icon or its letter, the attention dot, the tooltip, and the clicks and the wheel of this guide). It is left of the
bell and is in the row only while it has an item.

## What is not in it yet

- Menus (their entries, submenus and checks) are #272: the menu of an item is only its object path for now.
- `OverlayIcon*` and `AttentionMovieName` are not read: an overlay icon is not drawn, and an attention movie is not
  played.
- The old X11 icons (XEmbed) are not offered (ADR 0105, point 3).
- The items of another watcher are read from its list at the start and at each of its signals. An item that it reports
  as gone (its `StatusNotifierItemUnregistered`) or whose program leaves the bus is removed.
