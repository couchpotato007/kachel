# Notifications

`kachel/notifications` is the notification service of the shell. It owns `org.freedesktop.Notifications`, keeps the
notifications on the screen and in the history, lets them expire, and tells the sender when one closes and which action
the user chose (ADR 0103). It draws nothing: a toast is program code that reads `shown()` and draws it.

## Starting the service

`start(options)` is an action: call it in `main`. It owns the name, serves the interface, and runs again on a hot
reload, keeping the notifications. `defaults()` gives the options that most programs want:

- `time`: the time of a notification that asks for none (5 s);
- `critical_time`: the time of a critical one (0 ms, which means it stays until it is closed);
- `history`: how many notifications the history keeps (100); a shown one is always in it;
- `rule`: a function of the notification and the time it asked for. It returns a `Verdict`: `Show(time)` shows it for
  that time (`Show(0ms)` keeps it on the screen), `Keep` puts it in the history only, `Drop` leaves it nowhere and tells
  the sender that it closed.

A rule may change the options of one notification: `Show(1s)` gives it one second whatever it asked for.

## A list of toasts

This program shows the notifications of every app on one window, and keeps the messages of the mail app in the history
only. Hovering a toast holds its time, a click on it chooses its default action, and its close text dismisses it.

```kachel check
import "kachel/notifications"
import "kachel/shell"

-- The mail app keeps its messages in the history; every other notification is shown for the time it asked for.
fn rule(n: notifications.Notification, asked: Duration): notifications.Verdict
  if n.app == "mail" then notifications.Keep else notifications.Show(asked) end
end

-- One toast: its title and text, a text for each action, and one that closes it. Hovering holds its time; leaving releases it.
component Toast({n}: {n: notifications.Notification})
  Column { gap = 4px, padding = 8px, paint = [Fill(#1e293bf0)],
    on_hover = fn(h) if h then notifications.hold(n.id) else notifications.release(n.id) end end,
    on_click = fn() if n.has_default then notifications.invoke(n.id, "default") end end,
    -- The picture that the program sent, else its icon as a text. A broken picture is shown as failed (W0017).
    match n.picture
      Some(p) => Box { width = 48px, height = 48px, paint = [Image(p, {fit = Contain})] }
      None => Text { text = n.icon }
    end,
    Text { text = n.title },
    Text { text = n.text },
    Row { gap = 4px,
      for a in n.actions key a.name do
        Text { text = a.label, on_click = fn() notifications.invoke(n.id, a.name) end },
      end,
      Text { text = "close", on_click = fn() notifications.dismiss(n.id) end },
    },
  }
end

component Toasts()
  Column { gap = 6px,
    for n in notifications.shown() key n.id do
      Toast { n = n },
    end,
  }
end

pub fn main()
  notifications.start({time = 5s, critical_time = 0ms, history = 100, rule = rule})
  shell.window(Toasts {})
end
```

The list of toasts is the program's own drawing: `shown()` gives the notifications on the screen, oldest first. The key
`n.id` keeps the toast of a notification when another one comes or goes. A program may replace a notification under the
same id: the toast is a component, so it stays and shows the new title and picture.

The sample bar shows its toasts on the focused output, in a panel: `examples/bar/toasts.kl` (#269) has the layout, at most five
toasts with the critical ones first, and the text cut to the picture beside it.

## Actions, the default and the activation token

A notification's actions are in `n.actions`, each with the `name` the program sends and the `label` of its button. The
default action, the click on the toast itself, is not in that list: `n.has_default` says that there is one, and it is
chosen with the name `default`.

`invoke(id, name)` is the user's choice. The service asks the compositor for an activation token first (ADR 0103,
point 5), and then sends the sender the token and the action, in this order. A notification that is not `resident` is
closed after it, as `dismiss` closes it. A name that the notification does not have does nothing.

## Holding and releasing

`hold(id)` stops the time of a notification: it stays on the screen until `release(id)`, which gives it the time that
was left. Holding one that stays forever does nothing. A held notification stays held across a hot reload, and its time
goes on after the reload with what was left.

## Waiting

`waiting(id)` tells whether the program that sent notification `id` still waits for an answer: the notification is kept,
and the sender has not been told that it closed. A notification that expired, was dismissed or was closed by its sender
is not waiting. A program asks it to decide what a click does (the sample bar's history, `examples/bar/history.kl`, runs
the default action only while the notification waits).

## Closing

- `dismiss(id)`: the user closes it. It leaves the screen and the history, and the sender is told (reason 2).
- `dismiss_all()`: the same for every notification on the screen and in the history.
- A notification whose time is over leaves the screen and stays in the history, and the sender is told (reason 1).
  A transient one (hint `transient`) leaves the history too.
- The sender may close its own notification with `CloseNotification`: it leaves the screen and the history, and the
  sender is told (reason 3). This is the only way a notification leaves the history by the sender's hand.

## Do not disturb

`set_do_not_disturb(on)` sends the new notifications that the rule would show to the history only, except critical
ones. Turning it on does not take away what is shown, and turning it off shows nothing old. `do_not_disturb()` tells the
state.

## What the service receives

The contents are cut to these lengths, in characters, before anything else is done: the app name 200, the title 500,
the text 4000, the icon name or path 4096, an action label 200 and an action name 1000. There are at most 20 actions, and
a list of actions reads at most 200 strings. The names of
the actions are unique: a name that comes twice counts once. Line breaks in the title, the app name and the labels become spaces.

The text may carry the markup of the specification: `b`, `i`, `u`, `a`, `img`, `span` and `br` are removed (`br` becomes a
line break), and the four entities `&lt; &gt; &quot; &apos;` and `&#39; &#34;` are decoded, `&amp;` last. Any other `<`
stays as it is. The title has no markup by the specification. The icon is the hint `image-path` or `image_path`, else the program's icon name. A hint of the wrong type is as if it
were not there.

## Pictures and icons

`n.picture` is `Option[Bytes]`. The picture is the hint `image-data`, else `image_data`: a struct `(iiibiiay)` of width,
height, rowstride, alpha, bits per sample (8), channels (4 with alpha, else 3) and the bytes. The hint `icon_data`
is read only when the hints and the program name no icon. A picture is made by `icons.pixels` and scaled down to 128
pixels on its longest side. A picture of wrong sizes or of too few bytes is `Some` and shown as failed (W0017), not
dropped. `None` means no picture: draw `n.icon`, which is a name or a path. A replacement has the picture of its new call
only, and a dismissed notification frees its picture. The toast above shows the picture, else the icon.

## What is broadcast

The service's answers reach the sender, but its signals are sent on the session bus: `NotificationClosed`,
`ActivationToken` and `ActionInvoked` go to every program that listens on the bus, not only to the sender. The
activation token is among them, so any program on the session can read it and ask the compositor to raise a window with
it. The token of a notification comes before its `ActionInvoked`. The signals carry the ids, the reasons, the action keys
and the token, but not the title, the text or the icon of a notification.

## What is not in it yet

No answer field and no sounds. The history is kept in memory only; a restart forgets it.
