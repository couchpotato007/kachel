# Polkit

`kachel/polkit` is the agent of polkit for the session: a program that needs administrator rights asks polkit, and polkit asks this
agent for the password. The package shows nothing itself. The program that starts it shows the question (what is asked for, and
by which program) and answers it with the password or cancels it (ADR 0121, #351). The answer goes to polkit's helper
(`polkit-agent-helper-1`, which polkit makes setuid root); Kachel brings no setuid program.

## The functions

- `start()`: call it once in `main`. It serves polkit's calls on the system bus and registers the agent for this session. A reload
  of the program runs it again: the open questions end as failed, and the old registration is undone first.
- `available(): bool`: whether polkit is on the system bus. Without it nothing is asked.
- `registered(): bool`: whether polkit has accepted the agent.
- `problem_of(): Option[Problem]`: why the agent is not registered: `OtherAgent` (another agent of the session is registered; it is
  not pushed out), `Missing`, `NotAllowed`, `TimedOut` or `Refused`.
- `question(): Option[Question]`: the question that is shown, the first of the open ones. Its fields: `id`, `message` (what is asked
  for), `action` (polkit's action id), `program` (the name of the asking process, or empty), `user` (whose password is asked for,
  the own user when it is among the identities, else the first one, root), `prompt`, `error` (the last answer's problem, or empty),
  `busy` (the helper checks the password now) and `waiting` (how many questions wait behind it).
- `answer(id, password, callback)`: checks the password with polkit's helper. The callback runs once, with `Ok(())` when the password
  is right, else with the problem. A wrong password keeps the question open, so the user can try again; after three wrong passwords
  the question ends as failed. A second answer while the first is checked is refused.
- `cancel(id)`: ends the question: polkit gets `Cancelled`, and the program that asked gets it as its answer.

## A dialog

```kachel check
import "kachel/polkit"
import "kachel/shell"

fn outcome(r: Result[(), polkit.Problem]): string
  match r
    Ok(_) => "ok"
    Err(p) => p.text
  end
end

fn answer_with(password: string)
  match polkit.question()
    Some(q) => polkit.answer(q.id, password, fn(r) print("answer {outcome(r)}") end)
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
    Text { text = question_text() },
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
log and no problem text; a program must not keep it either.

## What is not here

- The socket of polkit's helper (`/run/polkit/agent-helper.socket`) is not used yet: the helper is started as a process, with the
  cookie and the password on its stdin. For tests, `KACHEL_POLKIT_HELPER=PATH` names a stand-in helper. A headless run talks to no
  helper unless that variable names one, so a test never answers a real question.
- Choosing among several identities (accounts, more steps) is not here; it is the next ticket of M17.
