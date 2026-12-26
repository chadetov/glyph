//! A bracketed, comma-separated list read off source text: a parameter list,
//! a call's arguments, a record type's fields or a record literal. The
//! writers insert or remove one item in the list's own layout, so a list
//! written one item per line stays that way, and a trailing comma stays.

use super::Prim;

/// One list, as byte offsets into the file's text.
#[derive(Debug)]
pub(super) struct List {
    /// The closing bracket.
    pub close: usize,
    /// Each item's text, trimmed of whitespace and comments.
    pub items: Vec<(usize, usize)>,
    /// The comma after the last item, when there is one.
    pub trailing: Option<usize>,
    /// Written one item per line.
    pub multi: bool,
    open: usize,
}

/// The list whose opening bracket is at `open` (`(`, `{` or `[`), or `None`
/// when the brackets do not close.
pub(super) fn read(text: &str, open: usize) -> Option<List> {
    let bytes = text.as_bytes();
    let closer = match bytes.get(open)? {
        b'(' => b')',
        b'{' => b'}',
        b'[' => b']',
        _ => return None,
    };
    let mut depth = 0i32;
    let mut i = open + 1;
    let mut item_start: Option<usize> = None;
    let mut item_end = 0usize;
    let mut items = Vec::new();
    let mut last_comma: Option<usize> = None;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'"' => {
                item_start.get_or_insert(i);
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                item_end = i + 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'(' | b'[' | b'{' => {
                item_start.get_or_insert(i);
                depth += 1;
                item_end = i + 1;
            }
            b')' | b']' | b'}' if depth > 0 => {
                depth -= 1;
                item_end = i + 1;
            }
            _ if c == closer && depth == 0 => {
                if let Some(s) = item_start.take() {
                    items.push((s, item_end));
                    last_comma = None;
                }
                let multi = text[open..i].contains('\n');
                return Some(List { open, close: i, items, trailing: last_comma, multi });
            }
            b',' if depth == 0 => {
                if let Some(s) = item_start.take() {
                    items.push((s, item_end));
                }
                last_comma = Some(i);
            }
            c if c.is_ascii_whitespace() => {}
            _ => {
                item_start.get_or_insert(i);
                // A multi-byte character ends where the next one starts.
                let mut j = i + 1;
                while j < bytes.len() && !text.is_char_boundary(j) {
                    j += 1;
                }
                item_end = j;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    None
}

/// The whitespace a line starts with, for the line holding `at`.
fn indent_of(text: &str, at: usize) -> String {
    let ls = text[..at].rfind('\n').map_or(0, |n| n + 1);
    text[ls..at].chars().take_while(|c| c.is_whitespace()).collect()
}

/// The primitive that inserts `item` so it becomes item `index` (from 0),
/// with the place the item's own text starts in the original text.
pub(super) fn insert(text: &str, list: &List, index: usize, item: &str) -> (Prim, usize) {
    let n = list.items.len();
    if n == 0 {
        let at = list.open + 1;
        return (Prim { start: at, end: at, new: item.to_string() }, at);
    }
    if index < n {
        let at = list.items[index].0;
        let new = match list.multi {
            true => format!("{item},\n{}", indent_of(text, at)),
            false => format!("{item}, "),
        };
        return (Prim { start: at, end: at, new }, at);
    }
    let (last_start, last_end) = list.items[n - 1];
    let indent = indent_of(text, last_start);
    match (list.trailing, list.multi) {
        (Some(c), true) => (Prim { start: c + 1, end: c + 1, new: format!("\n{indent}{item},") }, c + 1),
        (Some(c), false) => (Prim { start: c + 1, end: c + 1, new: format!(" {item},") }, c + 1),
        (None, true) => (Prim { start: last_end, end: last_end, new: format!(",\n{indent}{item}") }, last_end),
        (None, false) => (Prim { start: last_end, end: last_end, new: format!(", {item}") }, last_end),
    }
}

/// The primitive that removes item `index` (from 0) and the comma that
/// separates it from its neighbour.
pub(super) fn remove(list: &List, index: usize) -> Prim {
    let n = list.items.len();
    let (start, end) = match (n, index) {
        (1, _) => (list.open + 1, list.close),
        (_, i) if i + 1 < n => (list.items[i].0, list.items[i + 1].0),
        (_, i) => (list.items[i - 1].1, list.items[i].1),
    };
    Prim { start, end, new: String::new() }
}

/// The opening bracket of the list that follows `from`: whitespace and one
/// `<...>` of type arguments or generics may come first.
pub(super) fn open_after(text: &str, from: usize, bracket: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = from;
    let skip_ws = |mut i: usize| {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        i
    };
    i = skip_ws(i);
    if bytes.get(i) == Some(&b'<') {
        let mut depth = 0i32;
        while i < bytes.len() {
            match bytes[i] {
                b'<' => depth += 1,
                b'>' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                b'(' | b')' | b'{' | b'}' | b';' => return None,
                _ => {}
            }
            i += 1;
        }
        i = skip_ws(i + 1);
    }
    (bytes.get(i) == Some(&bracket)).then_some(i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, p: &Prim) -> String {
        format!("{}{}{}", &text[..p.start], p.new, &text[p.end..])
    }

    #[test]
    fn insert_and_remove_keep_the_layout() {
        let one = "f(a, g(b, \"x,)\"), c)";
        let l = read(one, 1).unwrap();
        assert_eq!(l.items.len(), 3);
        assert_eq!(apply(one, &insert(one, &l, 0, "z").0), "f(z, a, g(b, \"x,)\"), c)");
        assert_eq!(apply(one, &insert(one, &l, 3, "z").0), "f(a, g(b, \"x,)\"), c, z)");
        assert_eq!(apply(one, &remove(&l, 1)), "f(a, c)");
        assert_eq!(apply(one, &remove(&l, 2)), "f(a, g(b, \"x,)\"))");
        let multi = "{\n  a: 1,\n  b: 2,\n}";
        let l = read(multi, 0).unwrap();
        assert!(l.multi && l.trailing.is_some());
        assert_eq!(apply(multi, &insert(multi, &l, 2, "c: 3").0), "{\n  a: 1,\n  b: 2,\n  c: 3,\n}");
        assert_eq!(apply(multi, &remove(&l, 1)), "{\n  a: 1,\n}");
        let empty = "f()";
        let l = read(empty, 1).unwrap();
        assert_eq!(apply(empty, &insert(empty, &l, 0, "x").0), "f(x)");
        let single = "f(x)";
        let l = read(single, 1).unwrap();
        assert_eq!(apply(single, &remove(&l, 0)), "f()");
        assert_eq!(open_after("wrap<T>(x)", 4, b'('), Some(7));
        assert_eq!(open_after("wrap == x", 4, b'('), None);
    }
}
