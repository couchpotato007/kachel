# ADR 0108: Calls that return an element, and a component's body, follow their state

Status: proposed (decided by Claude, for review)

## Context

An `if`, `match` or `for` written as a child is a region: it follows the state it reads (ADR 0024, SPEC 10.2). Two other places looked
the same and were made once and never again, with no message: a child that is a call of a plain function (`Row { face(one) }`), and an `if`
or `match` that is the body of a component. A toast that is replaced under its id kept its old text (#268, #276).

## Decision

1. **A call as a child is a region.** A child `f(a, b)` whose value is an `Element` has a selector that gives the values of its arguments,
   and one branch that makes the call with them. The call is made again when the value of an argument changed, and only then: with equal
   values the instances in it and their state stay.
2. **Two kinds of argument are not compared**, and are evaluated in the branch: an argument whose type contains `Element`
   (`pad(Text { ... })`), whose own props are bindings already, and a function literal (`fn() ... end`), which reads its state when it runs.
   A call without any other argument is made once, as before.
3. **The body of a component that is an `if` or `match` is a region**, and a call there is one as in point 1. The same holds for the last
   expression of a branch of such a body, so nested `if`s follow too. A `return` in such a branch gives the branch's element.
4. **What is still made once:** an element bound to a name with `let`, and the state that a plain function reads by itself instead of
   through an argument. A plain function has no bindings of its own outside the props of its elements; a part with state is a component.
   Also made once: a plain `let` of a prop or of state in a component body, whose value is read when the component is made (the
   `derived` value is the live form); and the choice of an early `if ... then return ... end` statement in a branch, which is not
   the last expression, so the branch's `if` is not a region of its own and is decided when the branch is made.

## Alternatives

- A warning instead of the behaviour: the program would have to be rewritten into the form that the compiler can make itself.
- Making the call in the selector: every read would build a new element, and the instances would be lost with each change.

## Consequences

The lowering makes the regions out of what the IR has (`Child::Select`); neither backend and no runtime helper changes. The root of an
instance can be a region.

## Amendment: the function of a call is compared too (#405)

Status: proposed (decided by Claude, for review)

`page.body()` has no argument, so point 2 made it once: a `derived` page that changed kept the content of the old one, with no message.

- **A function that is a value** (a `state`, a `derived`, a prop, a field) is compared as an argument is, and the call is made with the
  compared value. A function of the program cannot change and is not compared.
- **Two closures are the same** when they are one function with the same captured values, word by word, and a captured heap value is the
  same only as the same object. So a `derived` that builds its record again with the same literals keeps the instances. `==` on functions
  stays an error; only the comparison of the signals sees this.
