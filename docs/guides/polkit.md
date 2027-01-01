# Polkit

`kachel/polkit` is the agent of polkit for the session: a program that needs administrator rights asks polkit, and polkit asks this
agent for the password. The package shows nothing itself. The program shows the question (what is asked for, and by which program)
and answers it with the password or cancels it (ADR 0121, #351). The answer goes to polkit's helper, straight from the program's
typed field, and nothing else holds it.

## The functions

- `start()`: call it once in `main`. It serves polkit's calls on the system bus and registers the agent for this session. A reload
  of the program runs it again: the open questions end as cancelled, and the old registration is undone first.
- `available(): bool`: whether polkit is on the system bus. Without it nothing is asked.
- `registered(): bool`: whether polkit has accepted the agent.
- `problem(): Option[Problem]`: why the agent is not registered: `OtherAgent` (another agent of the session is registered; it is
  not pushed out), `Missing` (no session, or polkit is not on the bus), `NotAllowed`, `TimedOut` or `Refused`.
- `question(): Option[Question]`: the question that is shown, the first of the open ones. Its fields: `id`, `message` (what is asked
  for), `action` (polkit's action id), `program` (the name of the asking process, or empty), `user` (whose password is asked for: the
  own user when it is among the identities, else the first one, which is root), `prompt` (the helper's prompt, empty until it
  comes), `error` (the last problem with the password, or empty), `note` (the helper's information, or empty), `busy` (the helper
  checks the password now) and `waiting` (how many questions wait behind it).
- `answer(id, password): Option[Problem]`: gives the password to the helper for question `id`. It returns `None` when the answer is
  sent. Otherwise it returns the problem that refuses it: `Missing` when there is no helper, `Refused` when no prompt is open, the
  password is being checked, or the password has a line end or a NUL. The result comes later, in the question: a right password ends
  the question, and a wrong one keeps it open with `error` set, so the user can try again. After three wrong passwords the question
  ends as failed.
- `cancel(id)`: ends the question: polkit gets `Cancelled`, and the helper's conversation is stopped.

## The helper

The helper is found in this order: `KACHEL_POLKIT_HELPER` (see below); the unix socket `/run/polkit/agent-helper.socket` where the
system has one; else polkit's own program `polkit-agent-helper-1` (in `/run/wrappers/bin`, `/usr/lib/polkit-1` or `/usr/libexec`).
Kachel brings no setuid program of its own. A headless run without the variable has no helper.

The session is `XDG_SESSION_ID` when it is set; else logind names the session of the user.
The conversation opens when the question is shown, so the helper's prompt is there when the user looks. Each prompt takes one
answer; a wrong password starts a new conversation for the next try.

For tests, `KACHEL_POLKIT_HELPER=PATH` names a stand-in: a socket, or else a program. A headless run talks to no helper unless that
variable names one, so a test never answers a real question.

## A dialog

```kachel check
import "kachel/polkit"
import "kachel/shell"

state typed: string = ""

fn answer_question(id: int)
  let password = typed
  typed = ""
  let _ = polkit.answer(id, password)
end

fn answer_with()
  match polkit.question()
    Some(q) => answer_question(q.id)
    None => ()
  end
end

fn cancel_open()
  match polkit.question()
    Some(q) => polkit.cancel(q.id)
    None => ()
  end
end

fn question_text(): string
  match polkit.question()
    Some(q) => "{q.message}, for {q.program}, password of {q.user}"
    None => "no question"
  end
end

component Bar()
  Column {
    Text { id = "question", text = question_text() },
    TextField { id = "password", text = typed, secret = true, height = 30px, on_change = fn(t) typed = t end,
      on_submit = fn(t) answer_with() end },
    Box { id = "cancel-button", width = 120px, height = 24px, on_click = fn() cancel_open() end,
      Text { text = "cancel" } },
  }
end

pub fn main()
  polkit.start()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
```

The password is the text of a `TextField` with `secret = true`, handed to `answer` in the click. The package keeps it in no state, no
log and no problem text. The program keeps it only in its typed field, which it clears after each answer, as the example does.

## What is not here

- Choosing among several identities (accounts) and more steps of the helper (a code after the password, a fingerprint, a text that
  the helper shows): the next ticket of M17 (#352).
- The helper itself was not run on a real machine: the protocol is the one of polkit's source (ADR 0121, "Built (#351)"); the tests
  use stand-ins.
- The password as Kachel holds it is the program's string: the runtime owns it, so Kachel cannot overwrite it. The native copy that is
  written to the helper is overwritten after the write. The program's own copy of the password is freed when the runtime drops it, not
  overwritten.
