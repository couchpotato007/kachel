# Fuzzy search (`std/fuzzy`)

`search` finds the entries of any list that match a query, best match first (ADR 0112, #284). It is for a launcher, a
picker or a filter over programs, files, windows or anything else that has text. A source is an ordinary function that
returns the list: `search` only ranks it.

## Searching a list

```kachel check
import "std/fuzzy"

type App = {name: string, comment: string, uses: int}

pub fn main()
  let apps = [{name = "File Manager", comment = "Browse the files", uses = 3}, {name = "Confirm", comment = "Ask first", uses = 9}]
  for m in fuzzy.search(apps, "fm", fn(a) [a.name, a.comment] end) do
    print("{m.item.name} {m.score}")
  end
end
```

- `texts(entry)` gives the texts to search, the most important first: here the name, then the comment. A text after the
  first scores 3/4 of what the same match would score in the first one.
- The query is split at white space into words. Every word must match one of the texts of an entry, and a word takes the
  text where it scores best. So `fire ed` finds an entry whose name has `fire` and whose comment has `ed`.
- A word matches when its letters occur in order, not next to each other: `fm` finds `File Manager`. The best placement
  counts. Case and accents do not count: `uber` finds `Über` and `strasse` finds `Straße`.
- A letter that starts a word, or follows the one before it directly, scores more. So `fm` ranks `File Manager` above
  `Confirm`, where the `m` is in the middle of a word.
- `search` returns a `Match[a]` per matching entry: `item` (the entry), `score` (higher is better) and `positions`.
- The order: best score first. Equal scores keep the order of the list. Entries that do not match are left out.
- An empty query, or one with only white space, returns every entry in its order with score 0 and no positions.
- A text is searched in its first 1000 characters only. A query word longer than 1000 characters matches nothing. The positions
  still count the characters of the whole text.

## Marking the matched characters

`positions` has one array per text, in the order of `texts`. Each array holds the scalar indices (as `std/str` counts
them) of the characters that matched, ascending and without repeats. An empty array means that the text did not match.

```kachel check
import "std/fuzzy"
import "std/str"
import "std/array"

-- The name with the matched letters in brackets: `[F]ile [M]anager`.
fn marked(name: string, positions: [int]): string
  var out = ""
  for i in range(0, str.len(name)) do
    let c = str.slice(name, i, i + 1)
    out = out .. (if array.contains(positions, i) then "[{c}]" else c end)
  end
  out
end

pub fn main()
  for m in fuzzy.search(["File Manager"], "fm", fn(n) [n] end) do
    print(marked(m.item, m.positions[0]))
  end
end
```

A `Text` takes such a string as its `text`, and the matched letters can be made visible with another color when the
program builds a row of them (see the guide `surfaces`).

## Mixing in your own ranking

`score` is the fuzzy score only. A launcher usually also wants the programs that were used often first. Add your own points
to the score and sort with `array.sort_by`, which is stable: equal totals keep the order of the search.

```kachel check
import "std/fuzzy"
import "std/array"

type App = {name: string, comment: string, uses: int}

pub fn main()
  let apps = [{name = "File Manager", comment = "Browse the files", uses = 3}, {name = "Files", comment = "Open a file", uses = 9}]
  let found = fuzzy.search(apps, "file", fn(a) [a.name, a.comment] end)
  let ranked = array.sort_by(found, fn(a, b) a.score + 2 * a.item.uses > b.score + 2 * b.item.uses end)
  for m in ranked do
    print(m.item.name)
  end
end
```

The points of your own (`uses`) and the fuzzy score are added by you: `search` does not know them. Keep the factor small
enough that a much better match still comes first.

## Limits

- The search runs on the list you give it, on every call: 1,000 entries take 1.0 to 1.9 ms on the JIT, the median of a search (ADR 0112,
  "Built (#284)"), so search again on each change of the query, not on each frame.
- A text is folded (no case, no marks, `ß` as `ss`, and so on), so two texts that differ only in these are the same
  for the search.
