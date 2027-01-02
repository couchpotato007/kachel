# 0110: A shell starts on the interpreter and changes to the JIT in place

Date: 2026-12-27 · Status: accepted (decided by the user in the M14 grilling session). The points under "Details" are proposed (decided by
Claude, for review). Amends ADR 0035 (point 1, "no mixed execution") and ADR 0059 (the default backend).

## Context
`kachel run` compiles the whole program before the first frame. Measured on the user's machine (i5-1135G7, Iris Xe, niri 26.04, 2026-12-27,
release build of ecdf6004, `examples/bar`, empty state, private bus, three runs each), time until the first frame is in the frame log:

| icon directories | interpreter | JIT |
|---|---|---|
| devshell, 44 data directories | 1.24 to 1.73 s | 2.80 to 2.90 s |
| the user's session, 11 | 0.48 to 0.52 s | 1.98 to 2.04 s |
| none (`KACHEL_ICON_DIRS` on an empty directory) | 0.30 to 0.35 s | 1.57 to 1.71 s |

So the JIT costs 1.3 to 1.6 s. The rest of the slow start is the icon lookup (ADR 0106, "Measured for M14"), not the GPU: the first frame with
the start of the GPU took about 0.18 s in the frame log. At rest the bar needs 117 MB on the interpreter and 99 MB on the JIT (one run each).

## Decision
1. **Without `--backend` a shell starts on the interpreter.** Another thread compiles the same program. `--backend=jit` and
   `--backend=interp` keep one backend from the first frame on.
2. **The change happens in place.** The runtime, the state, the surfaces, timers, subscriptions, bus names and open calls stay as they are;
   only the code behind the function values is replaced. `main` does not run again.
3. **It happens between two handlers.** The program thread runs no program code then, so no other quiet moment is needed.
4. **All or nothing.** When a function value cannot be matched to compiled code, the generation stays on the interpreter. State is
   never lost for it.
5. **A file saved during the compilation** drops its result. An old program never replaces a new one.
6. **Reloads take the same way** if the measurement shows that the user waits less. The goal is under 100 ms. *Decided by the
   measurement of #282 (see "Reloads (#282)"): a reload takes the same way, except a state that reaches a closure (rule 2 there).
   The goal is not met: the first frame comes at 114 to 135 ms.*

## Details (proposed by Claude, for review)
- Both backends have one value layout (ADR 0036), but a closure of the interpreter holds a function id and a compiled one a code address and
  an instance key. **A prototype comes first**: does every closure that a running shell holds give its instance, also a closure of a
  polymorphic function? If not, the interpreter notes the type arguments when it makes a closure.
- If the prototype shows that the change in place is not possible, the result is recorded here and the user decides again. The way over a reload,
  which runs `main` a second time, is not taken silently.
- A program that the JIT refuses stays on the interpreter with W0011, as today.
- `kachel inspect` shows the backend that runs and whether a compilation is under way.
- The compiling thread has a low priority, so that the first frames stay smooth on two cores. The memory of the compiler is given back after the change
  (ADR 0058).

## Alternatives
- **The change as a reload:** exists already, but everything that `main` starts would have to be carried over piece by piece.
- **A cache of machine code on disk:** the first start after each change stays slow, and it needs a rule for when an entry is outdated.
- **Only the interpreter:** simple, but slower handlers and animations, and more memory at rest.

## Answer of the prototype (#281)
**Yes, the change in place works.** The prototype (not merged) ran on the interpreter, compiled the same program before the start and changed at a
given turn of the event loop. Debug build, on the server:

- `examples/bar`: 551 to 555 live closures at turns 1, 2, 5 and 20, each matched to exactly one compiled entry. The change itself took 0.6 to 0.8 ms.
- All 110 `inspect` golden cases with the change at turns 1, 2 and 5: 105, 105 and 93 changed (the others end earlier or run no program), none refused;
  the output, the steps and the expectations were the same as without it.
- Two programs with closures in states, arrays, records, maps and enum payloads, closures of polymorphic functions at two types, a built-in as a value,
  timers and held elements: the same output and trees as on the interpreter alone and on the JIT alone, also for input after the change.
- The bar ended with no live object.

**Type arguments.** The interpreter knows them already: a closure keeps an instance id (`kachel_rt::subst`). Only a built-in used as a value has to note its
type. A list of all live closures costs nothing that can be measured (5 runs each: 2.90 s with it, 2.97 s without it, both 351 MB).

**Where a running shell holds a function value:** callbacks of timers, processes, answers and niri events (`event.rs`), D-Bus watches and calls
(`dbus/watch.rs`), arguments of services, callbacks of windows and bars (`shell.rs`), states and thunks of derived values and bindings (`nodes.rs`), the keys and
bodies of regions, props of elements, the globals, and the kept state of a reload. No place has to be searched: the closure object is
rewritten where it lies, and nothing stores the words of a closure outside of it.

**A function value on the stack:** the change runs at the start of an iteration of the event loop, which is never entered from a handler. So no program code is on
the stack. A reference that is held over the change stays valid, as the object keeps its address.

**Refused by the JIT, so such a program stays on the interpreter:** a polymorphic `let` that a lambda captures, and a dynamic function used as a value.

Not tested by the prototype: a reload into compiled code after the change, `fs.watch`, answers of processes and D-Bus after the change, a release build.

## Design for #277 (decided by Claude, for review)
1. **The program is shared, not checked again.** The names in the IR become `Arc<str>`, so a `Program` can be read by two threads.
2. **The compiling thread hands over by ending.** It makes the monomorphized program, the tables and the code alone and shares only the `Arc<Program>`. The program thread
   takes the result from `join`. Types and descriptors are never freed, so their addresses stay valid; the count of live objects moves with the result.
3. **Every initializer is compiled** (`monomorphize_all_lets`), as the interpreter has run every one, also in later generations of the run: cached
   code and kept closures need the same layout of the globals.
4. **Match first, then change.** Every live closure, every global and every component instance that the interpreter has made needs its counterpart. If one is
   missing, nothing is touched, the generation stays on the interpreter, and a warning with its own code names the function.
5. **Component instances** are translated when they are called. The tree never compares them.
6. **The list of live closures** is kept only while a change can still come.
7. **Which runs change:** a shell started without `--backend`. A program without a shell keeps the JIT. A reload takes the same way
   since #282 (see "Reloads (#282)").
8. **A reload during the compilation** cancels it: the thread looks at a flag between two functions, and its result is dropped.
9. **Tests hold the moment** with a switch of the environment: the change at a given turn, or when the inspector asks for it.

## Built (#277)
- **What is a shell.** `Program::is_shell` (`kachel-ir`): a program with a component, or with an element built in a function that
  `main` or an initializer reaches (calls, function values, lambdas and interpreted calls are followed). A plain script is no shell.
  Tests: `shell_tests.rs`.
- **The compile** runs on its own thread (`kachel-jit`, `pending.rs`) with the shared `Arc<Program>`, and hands its result over by
  ending. It runs at nice 10, but at the shell's own priority when the shell waits for it (`turn:N`, `ask`): beside busy
  processes the wait was ten times as long (#301). Test: `the_compile_thread_runs_at_nice_10_unless_it_is_awaited`. A reload
  cancels it between two functions and drops the result (`a_reload_during_the_compile_goes_on_without_error`). Point 5
  holds: a new generation never gets an old result.
- **The change** (`kachel-cli`, `first_plan` and `set_change`): only the first generation of a shell without `--backend` changes. A
  reload keeps today's way until #282, as point 7 says. Every live closure, global and component instance is matched first; one
  without a counterpart leaves the generation on the interpreter (point 4).
- **`KACHEL_CHANGE_AT`** (tests and agents): unset, or a value that is no moment (`turn:0`), changes as soon as the compile is ready;
  `turn:N` (N at least 1) changes at the start of iteration N and waits for the compile there; `ask` changes only when
  `backend.change` asks; `never` runs no compile (the switch of the comparisons).
- **`KACHEL_CHANGE_LOG=1`** prints `kachel: the shell changed to compiled code` on stderr when the change is applied. It is a test
  signal, not a diagnostic.
- **Inspector.** `backend` answers `running` (`interpreter` or `jit`), `change` (`none`, `compiling`, `done`, `refused`, `failed`),
  `instances` and `reason`; `backend.change` asks for the change (`kachel inspect backend change`). Tests: `inspect.rs` and the
  golden cases `tests/golden/inspect/backend_change` and `backend_refused`.
- **W0025** (registry): a change that the check refused. The shell stays on the interpreter, no state is lost, and the warning names
  the value, its function and its place. Test: `a_change_the_check_refuses_warns_w0025_and_the_shell_goes_on`.
- **W0011** in a shell: a construct the JIT refuses keeps the shell on the interpreter, and `backend` answers `failed` with the
  warning (`a_refused_construct_warns_once_and_the_shell_goes_on`, `a_refused_construct_fails_the_change_with_w0011_in_the_backend_answer`).
- **E0026**: a panic of the compile thread, or a compile that cannot start, leaves the shell on the interpreter and answers `failed`
  (`a_jit_panic_in_the_compile_is_e0026_and_the_shell_goes_on`; `kachel-jit` `change_tests.rs`: `a_panic_of_the_thread_is_an_error_result`,
  `a_thread_that_cannot_start_gives_an_error_result_at_once`).
- **Golden pass.** Every stepped golden case runs a third time with `KACHEL_CHANGE_AT=turn:2` and must answer `done`. `CHANGE_EXEMPT`
  is empty (the 19 cases of the first part are fixed in part C2). Test: `golden.rs`.
- **Shell tests across the change:** `shell_change.rs` (the default shell changes in a long run, a reload after the change keeps the
  state, timers, subscriptions, a held drag and an animation go on).

## Measured in #277
Release builds (`cargo build --release -p kachel-cli`, same profile and flags): `kachel-m13` is ecdf6004 (main, end of M13, built
from a detached worktree), `kachel-m14-277` is this branch at c400da6b. Nested niri (`scripts/nested-niri.sh`), `examples/bar` of this
branch for both binaries, the devshell's `XDG_DATA_DIRS`, an empty `XDG_STATE_HOME` per run, no `KACHEL_ICON_DIRS`, runs alternating.
The server has no GPU: the rendering is lavapipe, and the window is winit under software EGL. Raw files and the scripts:
`.agent-notes/measured-277/`. No build ran during the measurements.

1. **Time to the first frame** (ms, `KACHEL_FRAME_LOG` first line, 10 runs each):

   | build | median | range |
   |---|---|---|
   | m13 default (JIT) | 1377 | 1226 to 1611 |
   | m14 default | 475 | 392 to 962 |
   | m14 `--backend=interp` | 394 | 325 to 464 |
   | m14 `--backend=jit` | 1336 | 1238 to 1582 |

   The compile that runs beside the start costs 81 ms in the median (m14 default against interp). The JIT costs 942 ms (jit against interp).

2. **Time to the applied change** (m14 default, 10 runs, `KACHEL_CHANGE_LOG=1`): the first frame at 634 ms (497 to 779), the change at
   1992 ms (1750 to 2487), both from the start of the process.

3. **Memory at rest** (kB, 5 runs each; VmRSS, RssAnon and VmHWM read 15 s after the change for m14 default and after the first frame
   for m13 and interp; CPU in the 30 s after that):

   | build | VmRSS | RssAnon | VmHWM | CPU in 30 s |
   |---|---|---|---|---|
   | m13 default | 139840 (139000 to 142684) | 93452 (93052 to 93884) | 142092 (141988 to 142684) | 10 ms (10 to 20) |
   | m14 default | 137424 (137292 to 141644) | 93960 (93864 to 95104) | 191508 (191300 to 192484) | 20 ms (0 to 50) |
   | m14 interp | 157168 (153932 to 157368) | 99424 (96172 to 99612) | 157168 (153932 to 157368) | 20 ms (10 to 30) |

   The high-water mark of m14 default is about 54 MB above its VmRSS at rest (the compile); VmRSS at rest is 2.4 MB below m13.

4. **Frames during the compile.** A copy of `examples/bar` with one `Shader` that reads `in.time` (a measurement copy only, not in the
   repo) draws a frame on every tick. Five runs with the change and five with `KACHEL_CHANGE_AT=never`, each 20 s after its first
   frame. The change came at 1386 ms of the shell's clock (1055 to 1461; the shell's clock is aligned by the first frame line, with an
   error of about 10 ms). The `never` runs use the same split point. Intervals between frames, ms:

   | run | frames | median | p95 | longest | over 33 ms |
   |---|---|---|---|---|---|
   | default, before the change | 190 | 32.0 | 38.0 | 275 | 53 of 190 |
   | default, after the change | 5111 | 18.0 | 30.0 | 134 | 106 of 5111 |
   | never, before the split point | 296 | 18.0 | 31.0 | 624 | 10 of 296 |
   | never, after the split point | 4517 | 19.0 | 35.0 | 68 | 259 of 4517 |

   Before the change the frames are slower while the compile runs beside them (median 32 ms against 18 ms). After it they are as fast
   as without the compile. On lavapipe there is no GPU and no vsync: these are software frame times, not the user's machine.

**Unexpected, reported without a fix:** the interpreter at rest uses more memory than the JIT (157 MB against 137 MB VmRSS), the opposite
of the 117 MB against 99 MB that ADR 0110 gives from the user's machine. It is not a case of the 10 MB rule: m14 default is 2.4 MB below
m13. The first frame of m14 default is 21% after the interpreter's, under the 30% line.

## Reloads (#282)
Decided by Claude, for review, from the measurement of part A (the switch `KACHEL_RELOAD_INTERP`, removed again).

1. **A reload of a default shell starts on the interpreter and changes in place**, as the first generation does. `--backend=jit`
   and `--backend=interp` reload as before. The plan of a reload is chosen by `reload_plan` (`kachel-cli`) from the carried states.
2. **A state that the reload keeps and that reaches a closure takes today's way**: the new generation starts on the JIT. The
   interpreter cannot adopt such a state (ADR 0053, point 8), so it would start over. The test is the one `Interp::can_adopt` uses
   (`holds_closure`), applied to `Carry::states` before the plan is chosen. `examples/bar` carries no such state: every reload of
   it changed (the probe of #282 with three edits, each `done`), so the new way is taken there. The test
   `a_closure_in_state_is_carried_on_the_jit_only` passes unchanged; the new
   `a_closure_made_by_compiled_code_is_kept_across_a_reload_of_the_default_shell` shows the OLD closure after the reload.
   **Amended in #305** (decided by Claude, for review): the value decides, not its type. The test was `reach(ty).closure`, so a
   state that can hold a function took the slow way, and lost its value on the interpreter, although it held none. The Bluetooth
   package of `examples/bar` has such a state (the answer of an open pairing question, `None` nearly always), and with it every
   reload of the bar compiled before it started. Now only an open question has that cost. Test:
   `a_state_without_a_function_in_it_keeps_the_fast_reload` (`hot_reload`).
3. **The cause of the refused change after a reload (point 1)**: `Compiled::closure_table` listed only the closures of the code that
   one compile lowered. A reload compiles only the changed functions, so the closures made by the cached code (a timer's or a
   handler's closure, the `monitors.kl:51` of the example bar) were missing, and the change found "a closure with no compiled
   entry". The fix keeps the closure entries in the `JitCache`, each with a weak reference to the code unit that made it: a
   compile lists the entries of the code the cache holds, and a new entry replaces the old one of its key. The match is not
   loosened. Tests: `a_compile_with_cached_code_lists_the_closures_of_that_code` (`kachel-jit`, red before the fix), and
   `the_change_is_applied_after_each_of_three_reloads_with_a_small_edit` (`shell_change`, red without the fix: "the change is
   applied after reload 1 within 10 s").
   **Amended in #314:** the kept entries named their functions by the numbers of the program that made them. A reload that adds a
   function or a package moves the numbers, and the change was refused again ("a closure with no compiled entry", or "a closure
   whose environment differs", when the old number was another function's). The entries are now found by the content of the
   instance (its function word) and named by the numbers of the program that is compiled. Tests:
   `the_entry_of_a_cached_closure_names_its_function_in_the_new_program` (`kachel-jit`) and
   `the_change_is_applied_after_a_reload_that_adds_a_function` (`shell_change`), both red before.
4. **`reload.status`** (ADR 0031): `ms` ends at the first frame of the new generation (`ToProgram::Presented`, once per generation);
   a shell without a bar ends it at the start, as before. `change` is the state of `backend`. `compiled` is null before the first
   reload and while a compile runs; after a reload that changed it is the number of instances its compile made.
5. **Several saves before the compile** show the newest program on the interpreter and after the change, and the change compiles
   only what the saves changed: `several_saves_before_the_change_show_the_newest_program_and_compile_little` (3 instances, against
   11 for the first change). The cancelled compile keeps its cache by the unit tests `a_compile_cancelled_before_it_runs_gives_cancelled_and_the_cache_back`
   and `a_second_compile_with_the_returned_cache_compiles_no_instance`; no switch holds a compile in flight, so the shell test does not
   cancel one.

**Numbers** (release builds, `examples/bar`, default shell, fake clock, headless, lavapipe; one reload that fills the cache, then 10
reloads per edit, alternating the edit and the original text; medians with ranges, ms from the write of the edit; raw data and the
script in `.agent-notes/measured-282/`, `measure-282b.py`, `raw-b-*.json`):

| edit | before: first frame | after: first frame | after: reload's own `ms` | after: change applied |
|---|---|---|---|---|
| bar line | 229 (222 to 245) | 114 (110 to 132) | 108 (105 to 127) | 222 (218 to 244) |
| theme line | 230 (227 to 237) | 132 (122 to 154) | 126 (116 to 148) | 237 (221 to 270) |
| top line | 296 (282 to 307) | 135 (110 to 158) | 124 (105 to 144) | 318 (276 to 395) |

"Before" is the part-A binary (`kachel-282-before`), which reloads on the JIT: its change is not applicable. VmRSS after the 10 reloads
(and their changes): before 114, 113 and 116 MB; after 155, 155 and 142 MB. The frame log has no generation number, so the first
frame is the first line appended after the generation was seen (polling every 2 ms); the frame is drawn at once after the new
generation starts, so it and the generation time agree to a few ms.

**Is 100 ms met?** No. The first frame is 114 to 135 ms in the median. The rest of the reload is the check and the lowering (38 and
31 ms in part A's phase timings, which were removed with the switch: the timings were not kept), then the start of `main` and the first
frame. The split of the last part was not measured. A change of about 220 to 320 ms follows the first frame: the compile runs beside
the interpreter and is applied between two handlers (point 3).

**Memory over many reloads:** after 10 reloads of `examples/bar` RssAnon is 126 MB, against 111 MB of the binary of part A: a reload
that runs both engines has a higher peak, and the allocator keeps part of it. On top of that, memory grew with every reload, and
did so before #282: between reloads 10 and 60 by 0.44 MB per reload before #282 and by 0.72 MB after it.
heaptrack (the allocations that 8 and 32 or 48 reloads leave, compared by call stack) named two
causes, both fixed:

- **Interned types** (225 of 240 KB per reload): `install_enums` clears the type table of the thread, and the entries are leaked by
  design, so each generation and each compile thread made all of them again. #282 made it worse as a reload now runs two engines on
  two threads. The entries are now kept for the whole process, by type and layout (`KEPT`, `kachel-rt/src/typeinfo.rs`). Test:
  `a_type_is_interned_once_for_all_programs_and_threads`.
- **Fonts of the project** (11 KB per reload, the size of the font files): `forget_typefaces` gave each face a new id, and the font
  system never drops the font of an id. A face whose file did not change now keeps its id. Test:
  `an_unchanged_project_face_is_the_same_over_generations`.

What still grows, by design: the string literals of newly compiled code, which the JIT cache owns (6 small objects per edit of the
measured line), and one line of the log ring, which is capped.

With both fixes 4 KB per reload stay allocated (before: 240 KB), all of it these entries of the JIT cache. RssAnon still grows, by about
0.14 MB per reload (126 MB after 10 reloads, 138 after 60, 159 after 200): that is fragmentation in the allocator, not memory that is
held. With one arena (`MALLOC_ARENA_MAX=1`) it is 119 MB after 10 reloads and 128 MB after 100. The setting is not taken over: its
cost for the frames is not measured (open for the review of M14, #294).

## Measured in #294
The end of M14 (d162478d) against the end of M13 (ecdf6004), release builds, the same server without a GPU (lavapipe), with nothing else
running. The bar of M14 does not run on the M13 binary, so there are three rows: M13 with its own bar, M14 with the bar of M13 (the
language and the runtime alone), and M14 with its own bar (with the launcher, sound, OSD, brightness and clipboard). Medians with
ranges; raw data and scripts in `.agent-notes/measured-294/`.

| | M13, own bar | M14, bar of M13 | M14, own bar |
|---|---|---|---|
| first frame, nested niri, 10 runs, ms | 1361 (1235 to 1577) | 441 (412 to 564) | 511 (485 to 859) |
| reload of a bar line to the first frame, headless, 10 reloads, ms | 179 (173 to 189) | 97 (93 to 113) | 148 (133 to 164) |
| reload of a theme line to the first frame, ms | 183 (177 to 199) | 120 (105 to 142) | 140 (135 to 152) |
| reload of a bar line to the compiled code, ms | – | 187 (179 to 209) | 279 (244 to 305) |
| VmRSS at rest, 3 runs, MB | 140 (139 to 143) | 142 (141 to 146) | 160 (159 to 162) |
| RssAnon at rest, MB | 94 (93 to 94) | 95 (95 to 95) | 112 (112 to 112) |
| CPU in 30 s at rest, ms | 20 (0 to 50) | 40 (0 to 50) | 40 (0 to 50) |

The three shells rested side by side for the memory and the CPU; the times were measured one at a time. The stripped binary grows from
40.7 MB to 42.4 MB.

The start is 2.7 times as fast although the bar does more. The goal of a reload under 100 ms is not met by the bar of M14 (140 to 148 ms);
it grew with the bar: the same binary needs 97 to 120 ms for the bar of M13. The 18 MB more at rest also come with the new bar, not with
the runtime; which part of the bar needs them was not looked at.

## Measured in #314
The end of M15 against the end of M14 (c2c58bdd), release builds, the same way as in #294 and on the same server, but with other load on
it (load average about 3): the times of M14 are higher than in #294, so compare the columns, not the sections. The bar of M15 has the
control centre, Wi-Fi, Bluetooth, power, session, settings, monitors, wallpaper, lock and idle: 11,607 lines instead of 5,888. Medians with
ranges; raw data and scripts in `.agent-notes/measured-314/`.

| | M14, own bar | M15, bar of M14 | M15, own bar |
|---|---|---|---|
| first frame, nested niri, 10 runs, ms | 628 (609 to 888) | 626 (557 to 1251) | 795 (745 to 858) |
| reload of a bar line to the first frame, headless, 10 reloads, ms | 176 (168 to 194) | 177 (170 to 196) | 257 (237 to 331) |
| reload of a theme line to the first frame, ms | 197 (190 to 205) | 188 (185 to 195) | 264 (254 to 274) |
| reload of a bar line to the compiled code, ms | 328 (313 to 368) | 327 (308 to 343) | 466 (447 to 642) |
| VmRSS at rest, 3 runs, MB | 160 (156 to 160) | 127 (124 to 137) | 147 (144 to 149) |
| RssAnon at rest, MB | 112 (112 to 113) | 77 (76 to 85) | 97 (96 to 97) |
| CPU in 30 s at rest, ms | 10 (0 to 10) | 10 (0 to 10) | 0 (0 to 10) |

The stripped binary grows from 42.4 MB to 43.2 MB.

**Memory: the goal of M15 (at most 5 MB more at rest) is met: 15 MB less.** The first measurement missed it by far (150 MB of RssAnon). A
heap profile showed why: a run kept the result of the checker, the syntax trees and the types, until its end, although only the lowering
reads it; that was more than half of the live heap and grew with every line of the bar. It is now freed after the first presented frame
(`StartupData` in `kachel-cli`), so that it does not delay the frame. This also explains the 18 MB that #294 left open. What is left grows
with the program: 20 MB between the two bars. After the first reload the checked packages are kept on purpose (ADR 0097): 178 MB of VmRSS
after eleven reloads of the bar of M15, 163 MB for M14.

**Time: the start and the reload grew with the bar, not with the runtime.** The same binary is as fast as M14 with the bar of M14. The goal of
a reload under 100 ms is still not met.

## Measured in #332
The end of M16 (fd1ee764) against the end of M15 (8c6b76c6), release builds, with no system bus. The machine is not the one of #294 and #314,
and other work ran on it (load average 5 to 19), so compare the columns, not the sections. The three setups take turns. The bar has as many
lines as before (11,574 instead of 11,607), but the built-in packages that it uses grew: all of `kachel-std` has 16,196 lines instead of
5,604. Medians with ranges.

| | M15, own bar | M16, bar of M15 | M16, own bar |
|---|---|---|---|
| first frame, nested niri, 10 runs, ms | 325 (318 to 941) | 336 (319 to 460) | 535 (509 to 663) |
| first reload, headless, 1 run, ms | 299 | 231 | 386 |
| reload of a bar line to the first frame, headless, 10 reloads, ms | 116 (107 to 163) | 108 (105 to 146) | 176 (170 to 210) |
| reload of a bar line to the compiled code, ms | 353 (315 to 448) | 317 (310 to 396) | 456 (448 to 504) |
| VmRSS at rest, nested niri, 3 runs, MB | 194 (194 to 195) | 195 (194 to 196) | 236 (236 to 236) |
| RssAnon at rest, MB | 98 (98 to 99) | 98 (98 to 99) | 139 (139 to 139) |
| CPU in 30 s at rest, ms | 10 (10 to 10) | 0 (0 to 10) | 10 (0 to 10) |
| VmRSS after 11 reloads, headless, MB | 203 | 212 | 324 |

The stripped binary grows from 43.2 MB to 45.4 MB.

**The runtime is as fast and as small as in M15; the start, the reload and the memory grew with the built-in packages.** They are analysed
and compiled with every program that imports them. `kachel check` of the bar alone takes 0.73 s instead of 0.35 s, which is most of the
difference at the start. The tests in the packages are not the reason: they are less than a tenth of the lines of `network`, `bluetooth`,
`power` and `audio`. What would help is to keep the result of the analysis of the built-in packages, which cannot change while the binary
stays the same; that is a change of the compiler and not part of M16.

Sixty reloads in a row add about 1 MB each, in M15 as in M16. This matters only while a program is being edited.

## Measured in #337
Status of this section: proposed (decided by Claude, for review). Where the time and the memory of the start went, measured on the end of M16 with
`kachel check examples/bar` (release):

| phase | ms | what grew |
|---|---|---|
| load and parse | 45 | |
| check of all packages, one after another | 208 | `kachel/network` 75, the bar's own package 65, `monitors` 11, `bluetooth` 10; a fifth of it made texts that only queries read |
| shader step | 85 | it lowered the whole program, which the run then lowered again (42) |
| monomorphization | 40 | |
| JIT | 1,390 | on a thread, after the first frame |

The check was the largest part. Of the memory at rest, 23 MB were the types at the 73,000 expressions of the program, and only 2,800 of them (3 MB) were different.

**What was done.** Nothing is kept on disk, so no old result can be used by a new binary.
- The built-in packages are parsed and checked side by side, in the order of their imports. The project's own packages follow as before.
- A run, a reload and `bench` leave out the texts and annotations that only `query`, `annotate` and the language server read (`Cache::without_queries`).
- The program is lowered once: the program of the shader step is the program of the run. A run lowers only what it can reach from `main`, the components, the
  initializers and the shader functions (`lower_for_run`), so an unused part of a package costs only its check, and tests are left out. A package that is not
  imported is not even parsed.
- Equal types of the expressions of a program are one value (`SharedTy`).

The three builds take turns on one machine with other work (load average 3 to 12), so compare the columns with each other, not with the sections above. Medians with ranges.

| | M15, own bar | end of M16 | #337 |
|---|---|---|---|
| first frame, nested niri, 10 runs, ms | 284 (276 to 482) | 477 (449 to 640) | 296 (274 to 550) |
| VmRSS at rest, nested niri, 3 runs, MB | 164 | 204 (204 to 205) | 173 (173 to 187) |
| RssAnon at rest, MB | 94 (93 to 94) | 134 (134 to 135) | 103 (103 to 113) |
| first reload, headless, 1 run, ms | 320 | 492 | 282 |
| reload of a bar line to the first frame, headless, 10 reloads, ms | 200 (191 to 297) | 270 (264 to 321) | 152 (149 to 165) |
| VmRSS after 11 reloads, headless, MB | 183 | 294 | 219 |

**The start is back at the value of M15, and the reload is faster than in M15** (on the scale of #332, where M15 took 116 ms: about 90 ms). At rest 9 MB more
than M15 remain of 40; on the interpreter alone it is as small as M15 (45 and 46 MB of RssAnon, headless). The rest is on the side of the
compiled code (81 and 66 MB with the JIT, headless).

## Measured in #356
Status of this section: proposed (decided by Claude, for review). The end of M17, with the tools and the machine of #337: release builds, each with the
sample bar of its own milestone, taking turns, with no other build or test at the same time (load average 2 to 4). Medians with ranges.

| | M15, own bar | end of M16 | end of M17 |
|---|---|---|---|
| first frame, nested niri, 10 runs, ms | 294 (267 to 699) | 480 (451 to 673) | 321 (293 to 516) |
| VmRSS at rest (after 6 s), nested niri, 3 runs, MB | 165 (164 to 176) | 206 | 179 (179 to 184) |
| RssAnon at rest, MB | 95 (94 to 102) | 135 | 108 (108 to 113) |
| first reload, headless, 1 run, ms | 462 | 534 | 300 |
| reload of a bar line to the first frame, headless, 10 reloads, ms | 189 (183 to 205) | 287 (267 to 313) | 196 (185 to 220) |
| VmRSS after 11 reloads, headless, MB | 184 | 297 | 228 |

**The goal of #337 holds:** the first frame is under its 325 ms, the memory at rest under its 194 MB, and a reload is a third faster than in M16. Against M15
side by side, M17 takes 27 ms more for the first frame, 7 ms more for a reload and 14 MB more at rest. #337 alone had a reload of 152 ms beside 200 ms of M15, so
the tickets after it cost a part of that gain. What each of them costs was not measured; the bar of M17 also shows more (load, processes, night light, the
administrator question, the spectrum). The bar of M16 does not run on M17: #349 changed the error of `kachel/brightness` from a text to a `Problem`.
