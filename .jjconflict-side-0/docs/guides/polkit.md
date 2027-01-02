# Polkit

`kachel/polkit` is the agent of polkit for the session: a program that needs administrator rights asks polkit, and polkit asks this
agent for the password. The package shows nothing itself. The program shows the question (what is asked for, by which program, for
which account, and what the helper asks for now), and answers it or cancels it (ADR 0121, #351, #352). The answer goes to polkit's
helper, straight from the program's typed field, and nothing else holds it.

## The functions

- `start()`: call it once in `main`. It serves polkit's calls on the system bus and registers the agent for this session. A reload
  of the program runs it again: the open questions end as cancelled, and the old registration is undone first.
- `available(): bool`: whether polkit is on the system bus. Without it nothing is asked.
- `registered(): bool`: whether polkit has accepted the agent.
- `problem(): Option[Problem]`: why the agent is not registered: `OtherAgent` (another agent of the session is registered; it is
  not pushed out), `Missing` (no session, or polkit is not on the bus), `NotAllowed`, `TimedOut` or `Refused`.
- `question(): Option[Question]`: the question that is shown, the first of the open ones. Its fields: `id`, `message` (what is asked
  for), `action` (polkit's action id), `program` (the name of the asking process, or empty), `user` (whose password is asked for: the
  account the helper is started for, at first the own user when it is among the identities, else the first one, which is root),
  `users` (the accounts that polkit named: a `User` with `uid`, `name` and `label`; the own account comes first when it is among
  them), `step` (what the helper asks for now, see below), `error` (the last problem with the password, or empty), `note` (the
  helper's information, or empty), `busy` (the helper checks the answer now) and `waiting` (how many questions wait behind it).
- `choose(id, uid): Option[Problem]`: asks for the account `uid` of question `id` instead. The helper that runs now ends, and a new
  one starts for that account; the error, the note and the count of wrong passwords start again. It returns `None` when it starts,
  and `Refused` ("polkit did not name this account") for an account that polkit did not name. It works in any step, also while the
  helper waits for a fingerprint.
- `answer(id, password): Option[Problem]`: gives the answer to the helper's open prompt of question `id`: the password, or a code
  that is shown as typed. It returns `None` when the answer is sent. Otherwise it returns the problem that refuses it: `Missing` when
  there is no helper, `Refused` when no prompt is open, the answer is being checked, or the answer has a line end or a NUL. The
  result comes later, in the question: a right answer goes on (to the next prompt, or ends the question), and a wrong one keeps it
  open with `error` set, so the user can try again. After three wrong passwords the question ends as failed.
- `cancel(id)`: ends the question: polkit gets `Cancelled`, and the helper's conversation is stopped.

## The steps of the helper

`step` is what the helper asks for now, a `Step` with the helper's text:

- `Secret(text)`: a prompt with hidden input, for a password. Show a `TextField` with `secret = true`.
- `Shown(text)`: a prompt with shown input, for a code. Show a `TextField` that is not secret. The answer is still a secret of the
  program: the package keeps it nowhere else.
- `Wait(text)`: no prompt, so no field: the helper says what to do (a fingerprint: "Place your finger on the reader"). The text is ""
  before the helper says anything. The step can end without an answer of the user: a fingerprint that is read ends the question by
  the helper's own success.

A question can have several prompts in a row (a password, then a code); each prompt takes its own answer. An answer without an open
prompt is refused. An error and a note of the helper (`error`, `note`) are shown until the user's next answer or the choice of another
account; they never take the question off the screen. A text of the helper is one line: control characters become spaces, and it is
cut at 300 characters.

Polkit's own stack decides the order: a fingerprint that fails may go on to the password in the same conversation, with the error
and the note shown before the password prompt.

The real fingerprint reader was not checked on real hardware: its steps are tested with the stand-in of the helper only.

## The helper

The helper is found in this order: `KACHEL_POLKIT_HELPER` (see below); the unix socket `/run/polkit/agent-helper.socket` where the
system has one; else polkit's own program `polkit-agent-helper-1` (in `/run/wrappers/bin`, `/usr/lib/polkit-1` or `/usr/libexec`).
Kachel brings no setuid program of its own. A headless run without the variable has no helper.

The session is `XDG_SESSION_ID` when it is set; else logind names the session of the user.
The conversation opens when the question is shown, so the helper's prompt is there when the user looks. A question that waits
behind another one has no helper yet, so two fingerprint conversations never ask for the one reader at the same time. Each prompt takes one
answer; a wrong password starts a new conversation for the next try.

For tests, `KACHEL_POLKIT_HELPER=PATH` names a stand-in: a socket, or else a program ("Testing the dialog" below). A headless run
talks to no helper unless that variable names one, so a test never answers a real question.

## Accounts

With one account the dialog has nothing to choose. When polkit names several (for example the own account and root), `users`
lists them, and `choose(id, uid)` starts the helper for another one. Show the list only when `len(users) > 1`, and clear the typed
field when the account changes: the text was typed for the other one. The typed text belongs to the question it was typed for
(`typed_for` above): a text typed for one question never answers another, and it is cleared when polkit ends a question itself.

## A dialog

```kachel check
import "kachel/polkit"
import "kachel/shell"

state typed: string = ""
state typed_for: int = -1

fn question_id(): int
  match polkit.question()
    Some(q) => q.id
    None => -1
  end
end

-- The typed text is kept with the question it was typed for, and forgotten when the question changes (also when polkit
-- ends it by itself).
fn forget()
  typed = ""
  typed_for = -1
end

fn type_for(id: int, t: string)
  typed_for = id
  typed = t
end

-- The text typed for question `id` (empty for another question); the field is cleared in the same step.
fn take_for(id: int): string
  let password = if typed_for == id then typed else "" end
  forget()
  password
end

fn answer_question(id: int)
  let _ = polkit.answer(id, take_for(id))
end

fn answer_with()
  match polkit.question()
    Some(q) => answer_question(q.id)
    None => ()
  end
end

fn cancel_open()
  forget()
  match polkit.question()
    Some(q) => polkit.cancel(q.id)
    None => ()
  end
end

fn question_text(): string
  match polkit.question()
    Some(q) => "{q.message}, for {q.program}, password of {q.user} {q.error}"
    None => "no question"
  end
end

component Bar()
  Column {
    Text { id = "question", text = question_text() },
    TextField { id = "password", text = if typed_for == question_id() then typed else "" end, secret = true, height = 30px,
      on_change = fn(t) type_for(question_id(), t) end, on_submit = fn(t) answer_with() end },
    Box { id = "cancel-button", width = 120px, height = 24px, on_click = fn() cancel_open() end,
      Text { text = "cancel" } },
  }
end

pub fn main()
  polkit.start()
  shell.on_change(fn() question_id() end, fn(_) forget() end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
```

The password is the text of a `TextField` with `secret = true`, handed to `answer` in the click. The package keeps it in no state, no
log and no problem text. The program keeps it only in its typed field, which it clears after each answer.

## Testing the dialog

A headless run needs two stand-ins: a fake bus with polkit on it, and a helper that asks for the password. Nothing of the system is
asked. The fake bus (`--fake dbus=dbus.json`, see the dbus guide) has polkit's service, the owner of its name, and the question as a
`call` in `events`. The question goes to the object of Kachel's agent, `/org/kachel/polkit/agent`, and its `sender` must be the owner
that `GetNameOwner` answers: a question of anybody else is refused. Its six arguments are the action, the message, an icon, the details,
the cookie, and the accounts by their user ids.

```json
{"services": {
  "org.freedesktop.DBus": {"bus": "system", "objects": {"/org/freedesktop/DBus": {"org.freedesktop.DBus": {"methods": {
    "GetNameOwner": {"answer": [{"Str": ":1.1"}]}}}}}},
  "org.freedesktop.PolicyKit1": {"bus": "system", "objects": {"/org/freedesktop/PolicyKit1/Authority": {
    "org.freedesktop.PolicyKit1.Authority": {"properties": {"BackendName": {"Str": "polkit"}}, "methods": {
      "RegisterAuthenticationAgent": {"answer": []}, "UnregisterAuthenticationAgent": {"answer": []}}}}}}},
 "events": [{"after_ms": 1000, "call": {"bus": "system", "path": "/org/kachel/polkit/agent",
   "interface": "org.freedesktop.PolicyKit1.AuthenticationAgent", "method": "BeginAuthentication", "sender": ":1.1", "args": [
     {"Str": "org.example.make"}, {"Str": "Make a change"}, {"Str": ""}, {"Dict": ["s", "s", []]}, {"Str": "c1"},
     {"Array": ["(sa{sv})", [{"Struct": [{"Str": "unix-user"},
       {"Dict": ["s", "v", [[{"Str": "uid"}, {"Variant": {"UInt32": 0}}]]]}]}]]}]}}]}
```

The helper speaks in lines. A program gets the user as its argument and the cookie as its first line of input; a socket gets the
user and then the cookie, each as a line. Then it writes one line per message: `PAM_PROMPT_ECHO_OFF text` (the step `Secret`),
`PAM_PROMPT_ECHO_ON text` (`Shown`), `PAM_TEXT_INFO text` (the note) or `PAM_ERROR_MSG text` (the error). Each prompt waits for one
line, the answer. The last line is `SUCCESS` or `FAILURE`. A stand-in that takes the password `right`:

```sh
#!/bin/sh
read -r cookie
echo "PAM_PROMPT_ECHO_OFF Password: "
read -r answer
if [ "$answer" = right ]; then echo SUCCESS; else echo "PAM_ERROR_MSG Sorry, try again."; echo FAILURE; fi
```

```sh
chmod +x helper.sh
XDG_SESSION_ID=1 KACHEL_POLKIT_HELPER=$PWD/helper.sh kachel run --headless --fake time=clock.json --fake dbus=dbus.json \
  --inspect-socket s.sock dialog.kl &
kachel inspect --socket s.sock clock.advance by=1500
kachel inspect --socket s.sock click surface=bar-HEADLESS-1 node=#password
kachel inspect --socket s.sock type surface=bar-HEADLESS-1 text=right
kachel inspect --socket s.sock key surface=bar-HEADLESS-1 key=Return
kachel inspect --socket s.sock tree
```

`clock.json` is `{"start": "2026-01-01T12:00:00Z"}`. `XDG_SESSION_ID` saves the question to logind for the session.

## What is not here

- The helper itself was not run on a real machine: the protocol is the one of polkit's source (ADR 0121, "Built (#351)" and
  "Built (#352)"); the tests use stand-ins. A real fingerprint reader is not checked on real hardware.
- The password as Kachel holds it is the program's string: the runtime owns it, so Kachel cannot overwrite it. The native copy that is
  written to the helper is overwritten after the write. The program's own copy of the password is freed when the runtime drops it, not
  overwritten.
