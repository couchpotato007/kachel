//! Exhaustiveness and redundancy of patterns, by Maranget's usefulness algorithm ("Warnings for pattern
//! matching", 2007). A pattern is simplified to `Pat`: variants of an enum, booleans (a variant of a built-in
//! two-constructor enum), literals of an infinite type, tuples and records. Guards are not part of this
//! module: the caller leaves guarded arms out of the rows.

/// The id of the built-in enum `bool`: its constructors are `false` (tag 0) and `true` (tag 1).
pub(crate) const BOOL: usize = usize::MAX;

/// The constructors of an enum: the name and the number of payload fields of each variant, by tag.
pub(crate) type Sig = Vec<(String, usize)>;

/// A simplified pattern.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Pat {
    Wild,
    /// A variant of enum `enum_id` with tag `tag`, and its payload patterns.
    Ctor { enum_id: usize, tag: usize, args: Vec<Pat> },
    /// A literal of an infinite type, by its text (`1`, `"a"`). Never a complete signature.
    Lit(String),
    Tuple(Vec<Pat>),
    /// A record pattern: the fields it names. Columns are normalised to one label set (see `normalise`).
    Record(Vec<(String, Pat)>),
}

/// The constructor a non-wildcard head stands for, without its arguments.
#[derive(Debug, Clone, PartialEq)]
enum Key {
    Ctor(usize, usize),
    Lit(String),
    Tuple(usize),
    Record(Vec<String>),
}

fn key_of(p: &Pat) -> Option<Key> {
    match p {
        Pat::Wild => None,
        Pat::Ctor { enum_id, tag, .. } => Some(Key::Ctor(*enum_id, *tag)),
        Pat::Lit(text) => Some(Key::Lit(text.clone())),
        Pat::Tuple(items) => Some(Key::Tuple(items.len())),
        Pat::Record(fields) => Some(Key::Record(fields.iter().map(|(l, _)| l.clone()).collect())),
    }
}

fn arity(key: &Key, sigs: &dyn Fn(usize) -> Sig) -> usize {
    match key {
        Key::Ctor(enum_id, tag) => sigs(*enum_id)[*tag].1,
        Key::Lit(_) => 0,
        Key::Tuple(n) => *n,
        Key::Record(labels) => labels.len(),
    }
}

/// The arguments of a non-wildcard head, padded with wildcards to `arity`.
fn args_of(p: &Pat, arity: usize) -> Vec<Pat> {
    let mut args = match p {
        Pat::Ctor { args, .. } | Pat::Tuple(args) => args.clone(),
        Pat::Record(fields) => fields.iter().map(|(_, p)| p.clone()).collect(),
        _ => Vec::new(),
    };
    args.resize(arity, Pat::Wild);
    args
}

/// Gives every record in column 0 the union of the labels of all of them, filling the missing ones with
/// wildcards. Records are single-constructor, so the union is their constructor.
fn normalise(rows: &mut [Vec<Pat>]) {
    let mut labels: Vec<String> = Vec::new();
    for row in rows.iter() {
        if let Some(Pat::Record(fields)) = row.first() {
            for (l, _) in fields {
                if !labels.contains(l) {
                    labels.push(l.clone());
                }
            }
        }
    }
    labels.sort();
    if labels.is_empty() {
        return;
    }
    for row in rows.iter_mut() {
        if let Some(Pat::Record(fields)) = row.first() {
            let filled = labels
                .iter()
                .map(|l| {
                    let p = fields.iter().find(|(m, _)| m == l).map_or(Pat::Wild, |(_, p)| p.clone());
                    (l.clone(), p)
                })
                .collect();
            row[0] = Pat::Record(filled);
        }
    }
}

/// The keys of the complete signature of a column whose heads are `heads` (non-empty), or `None` if the
/// column is incomplete. A complete signature lists every key; a column with an infinite type never is.
fn complete_keys(heads: &[Key], sigs: &dyn Fn(usize) -> Sig) -> Option<Vec<Key>> {
    match &heads[0] {
        Key::Lit(_) => None,
        Key::Tuple(n) => Some(vec![Key::Tuple(*n)]),
        Key::Record(labels) => Some(vec![Key::Record(labels.clone())]),
        Key::Ctor(enum_id, _) => {
            let all: Vec<Key> = (0..sigs(*enum_id).len()).map(|t| Key::Ctor(*enum_id, t)).collect();
            all.iter().all(|k| heads.contains(k)).then_some(all)
        }
    }
}

/// The rows whose head matches `key`, with the head replaced by its arguments; rows with a wildcard head
/// match every key.
fn specialise(rows: &[Vec<Pat>], key: &Key, sigs: &dyn Fn(usize) -> Sig) -> Vec<Vec<Pat>> {
    let n = arity(key, sigs);
    let mut out = Vec::new();
    for row in rows {
        let (head, rest) = row.split_first().expect("a row has a column");
        let mut new_row = match key_of(head) {
            None => vec![Pat::Wild; n],
            Some(k) if k == *key => args_of(head, n),
            Some(_) => continue,
        };
        new_row.extend(rest.iter().cloned());
        out.push(new_row);
    }
    out
}

/// The rows with a wildcard head, without the column.
fn default_rows(rows: &[Vec<Pat>]) -> Vec<Vec<Pat>> {
    rows.iter()
        .filter(|row| matches!(row[0], Pat::Wild))
        .map(|row| row[1..].to_vec())
        .collect()
}

fn key_pat(key: &Key, args: Vec<Pat>) -> Pat {
    match key {
        Key::Ctor(enum_id, tag) => Pat::Ctor {
            enum_id: *enum_id,
            tag: *tag,
            args,
        },
        Key::Lit(text) => Pat::Lit(text.clone()),
        Key::Tuple(_) => Pat::Tuple(args),
        Key::Record(labels) => Pat::Record(labels.iter().cloned().zip(args).collect()),
    }
}

/// Up to `limit` vectors of patterns of length `n` that no row of `rows` matches. Each one is a value
/// that the rows miss, with wildcards where the value does not matter. Empty if the rows are exhaustive.
pub(crate) fn missing(mut rows: Vec<Vec<Pat>>, n: usize, sigs: &dyn Fn(usize) -> Sig, limit: usize) -> Vec<Vec<Pat>> {
    if n == 0 {
        return if rows.is_empty() { vec![vec![]] } else { vec![] };
    }
    normalise(&mut rows);
    let heads: Vec<Key> = rows.iter().filter_map(|r| key_of(&r[0])).collect();
    if heads.is_empty() {
        return prefix_all(&Pat::Wild, missing(default_rows(&rows), n - 1, sigs, limit));
    }
    let mut out = Vec::new();
    if let Some(keys) = complete_keys(&heads, sigs) {
        for key in keys {
            let k = arity(&key, sigs);
            let sub = specialise(&rows, &key, sigs);
            for w in missing(sub, k + n - 1, sigs, limit - out.len()) {
                let (args, rest) = w.split_at(k);
                let mut row = vec![key_pat(&key, args.to_vec())];
                row.extend(rest.iter().cloned());
                out.push(row);
                if out.len() == limit {
                    return out;
                }
            }
        }
        return out;
    }
    // An incomplete column: a value whose head is a constructor no row names, or any value of an infinite type,
    // matches only the default rows.
    let rest = missing(default_rows(&rows), n - 1, sigs, limit);
    if rest.is_empty() {
        return out;
    }
    let candidates: Vec<Key> = match &heads[0] {
        Key::Ctor(enum_id, _) => (0..sigs(*enum_id).len())
            .map(|t| Key::Ctor(*enum_id, t))
            .filter(|k| !heads.contains(k))
            .collect(),
        _ => Vec::new(),
    };
    if candidates.is_empty() {
        // An infinite type: the head is a value that no literal names.
        return prefix_all(&Pat::Wild, rest).into_iter().take(limit).collect();
    }
    for key in candidates {
        let k = arity(&key, sigs);
        for w in &rest {
            let mut row = vec![key_pat(&key, vec![Pat::Wild; k])];
            row.extend(w.iter().cloned());
            out.push(row);
            if out.len() == limit {
                return out;
            }
        }
    }
    out
}

fn prefix_all(head: &Pat, rows: Vec<Vec<Pat>>) -> Vec<Vec<Pat>> {
    rows.into_iter()
        .map(|r| {
            let mut row = vec![head.clone()];
            row.extend(r);
            row
        })
        .collect()
}

/// Whether the vector `q` matches some value that no row of `rows` matches (Maranget's `U(P, q)`). A
/// match arm whose pattern is not useful after the unguarded arms before it is redundant.
pub(crate) fn useful(rows: &[Vec<Pat>], q: &[Pat], sigs: &dyn Fn(usize) -> Sig) -> bool {
    if q.is_empty() {
        return rows.is_empty();
    }
    // Records in the head column are normalised together with the rows.
    let mut all: Vec<Vec<Pat>> = rows.to_vec();
    all.push(q.to_vec());
    normalise(&mut all);
    let q = all.pop().expect("q was pushed");
    let rows = all;
    let rest = &q[1..];
    match key_of(&q[0]) {
        Some(key) => {
            let sub = specialise(&rows, &key, sigs);
            let mut qq = args_of(&q[0], arity(&key, sigs));
            qq.extend(q[1..].iter().cloned());
            useful(&sub, &qq, sigs)
        }
        None => {
            let heads: Vec<Key> = rows.iter().filter_map(|r| key_of(&r[0])).collect();
            if !heads.is_empty() {
                if let Some(keys) = complete_keys(&heads, sigs) {
                    return keys.iter().any(|key| {
                        let k = arity(key, sigs);
                        let sub = specialise(&rows, key, sigs);
                        let mut qq = vec![Pat::Wild; k];
                        qq.extend(rest.iter().cloned());
                        useful(&sub, &qq, sigs)
                    });
                }
            }
            useful(&default_rows(&rows), rest, sigs)
        }
    }
}

/// The text of a pattern in messages: `_`, `Rect(_, _)`, `Some(Circle(_))`, `(_, 1)`, `{x = _}`.
pub(crate) fn show(p: &Pat, sigs: &dyn Fn(usize) -> Sig) -> String {
    match p {
        Pat::Wild => "_".into(),
        Pat::Lit(text) => text.clone(),
        Pat::Ctor { enum_id, tag, args } => {
            let name = &sigs(*enum_id)[*tag].0;
            if args.is_empty() {
                name.clone()
            } else {
                let parts: Vec<String> = args.iter().map(|a| show(a, sigs)).collect();
                format!("{name}({})", parts.join(", "))
            }
        }
        Pat::Tuple(items) => {
            let parts: Vec<String> = items.iter().map(|a| show(a, sigs)).collect();
            format!("({})", parts.join(", "))
        }
        Pat::Record(fields) => {
            let parts: Vec<String> = fields.iter().map(|(l, a)| format!("{l} = {}", show(a, sigs))).collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `enum Shape Circle(float) Rect(float, float) end` and `enum Unit Only end` as signatures.
    fn sigs(id: usize) -> Sig {
        match id {
            0 => vec![("Circle".into(), 1), ("Rect".into(), 2)],
            BOOL => vec![("false".into(), 0), ("true".into(), 0)],
            _ => vec![("Only".into(), 0)],
        }
    }

    fn circle(p: Pat) -> Pat {
        Pat::Ctor { enum_id: 0, tag: 0, args: vec![p] }
    }

    fn rect(a: Pat, b: Pat) -> Pat {
        Pat::Ctor { enum_id: 0, tag: 1, args: vec![a, b] }
    }

    #[test]
    fn a_missing_constructor_gets_wildcard_arguments() {
        let rows = vec![vec![circle(Pat::Wild)]];
        let w = missing(rows, 1, &sigs, 4);
        assert_eq!(w.len(), 1);
        assert_eq!(show(&w[0][0], &sigs), "Rect(_, _)");
    }

    #[test]
    fn nested_missing_example_is_found_inside_the_payload() {
        let rows = vec![vec![circle(Pat::Wild)], vec![rect(Pat::Wild, Pat::Wild)]];
        assert!(missing(rows.clone(), 1, &sigs, 4).is_empty());
        let partial = vec![vec![circle(Pat::Wild)], vec![rect(Pat::Wild, Pat::Lit("1".into()))]];
        let w = missing(partial, 1, &sigs, 4);
        assert_eq!(show(&w[0][0], &sigs), "Rect(_, _)");
    }

    #[test]
    fn an_infinite_type_is_missing_a_wildcard() {
        let rows = vec![vec![Pat::Lit("1".into())]];
        let w = missing(rows, 1, &sigs, 4);
        assert_eq!(show(&w[0][0], &sigs), "_");
    }

    #[test]
    fn a_wildcard_row_is_redundant_after_it() {
        let rows = vec![vec![Pat::Wild]];
        assert!(!useful(&rows, &[circle(Pat::Wild)], &sigs));
        assert!(useful(&[vec![circle(Pat::Wild)]], &[rect(Pat::Wild, Pat::Wild)], &sigs));
    }

    #[test]
    fn booleans_are_a_complete_signature() {
        let t = Pat::Ctor { enum_id: BOOL, tag: 1, args: vec![] };
        let f = Pat::Ctor { enum_id: BOOL, tag: 0, args: vec![] };
        assert!(missing(vec![vec![t.clone()], vec![f]], 1, &sigs, 4).is_empty());
        let w = missing(vec![vec![t]], 1, &sigs, 4);
        assert_eq!(show(&w[0][0], &sigs), "false");
    }
}
