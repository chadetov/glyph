//! G409: whether a constant `regex.Pattern` compiles, decided when checking.
//!
//! `std/regex` compiles its pattern with `new RegExp(pattern)` or
//! `new RegExp(pattern, "g")`: no `u` or `v` flag, so the pattern is read
//! under the web-compatibility grammar of Annex B, over UTF-16 code units. A
//! pattern that does not compile throws a `SyntaxError` at the call. This is a
//! validator for that grammar, written against what V8 refuses: it says
//! "invalid" only where the engine throws, so a pattern it accepts compiles,
//! and one it refuses is E0276.
//!
//! Where the engines Glyph runs on differ, it follows the older ones (Node 18
//! to 22): a modifier group `(?i:...)` and a group name used twice, even in
//! two alternatives, are refused, because those engines throw on them.
//!
//! A pattern may hold the result of `regex.escape(s)` for a text `s` known
//! only at run time ([`Seg::Escaped`]). That result is a run of literal atoms,
//! possibly empty. The pattern is read twice, once with the run empty and once
//! with it as one atom, and refused where either reading fails; where the run
//! stands in a place whose meaning depends on its characters (after a `\`,
//! inside `{...}`, as a range end in a class, in a group name), it is refused
//! as [`Fault::Dependent`], since some text makes it throw.

/// One piece of a pattern's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seg {
    /// Text written in the program.
    Text(String),
    /// `regex.escape(s)` of a text known only at run time.
    Escaped,
    /// A `regex.Pattern` made elsewhere (a parameter, a call's result),
    /// checked where it was made, named as written. Its text is unknown, so
    /// it may be any valid pattern, `a|b` included.
    Opaque(String),
}

/// Why a pattern does not compile, and where (a position in characters,
/// counted from 0, in the pattern with every escaped run left out).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub fault: Fault,
    pub position: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    UnterminatedGroup,
    UnmatchedParen,
    NothingToRepeat,
    InvalidGroup,
    InvalidGroupName,
    DuplicateGroupName(String),
    InvalidNamedReference,
    MissingNamedGroup(String),
    UnterminatedClass,
    RangeOutOfOrder,
    TrailingBackslash,
    QuantifierOutOfOrder,
    QuantifiedLookbehind,
    NamedEscapeInClass,
    /// The pattern compiles for some texts given to `regex.escape` and not
    /// for others.
    Dependent,
    /// A `regex.Pattern` made elsewhere stands where its text decides whether
    /// the whole compiles: anywhere but alone inside `(?:` and `)`, or in a
    /// pattern that names a group or writes `\k`, where its own groups and
    /// references could collide with the rest.
    CannotCheck(String),
}

impl Fault {
    /// The fault as a phrase, in the engine's terms.
    pub fn describe(&self) -> String {
        match self {
            Fault::UnterminatedGroup => "unterminated group".to_string(),
            Fault::UnmatchedParen => "unmatched `)`".to_string(),
            Fault::NothingToRepeat => "nothing to repeat".to_string(),
            Fault::InvalidGroup => "invalid group".to_string(),
            Fault::InvalidGroupName => "invalid capture group name".to_string(),
            Fault::DuplicateGroupName(n) => format!("duplicate capture group name `{n}`"),
            Fault::InvalidNamedReference => "invalid named reference".to_string(),
            Fault::MissingNamedGroup(n) => {
                format!("`\\k<{n}>` names a group the pattern does not define")
            }
            Fault::UnterminatedClass => "unterminated character class".to_string(),
            Fault::RangeOutOfOrder => "range out of order in character class".to_string(),
            Fault::TrailingBackslash => "`\\` at end of pattern".to_string(),
            Fault::QuantifierOutOfOrder => "numbers out of order in `{}` quantifier".to_string(),
            Fault::QuantifiedLookbehind => "a lookbehind cannot be repeated".to_string(),
            Fault::NamedEscapeInClass => {
                "`\\k` inside a character class of a pattern with named groups".to_string()
            }
            Fault::Dependent => {
                "whether it compiles depends on the text given to `regex.escape`".to_string()
            }
            Fault::CannotCheck(n) => format!(
                "`{n}` is a `regex.Pattern` made elsewhere, joined here with other text, so whether the whole compiles cannot be checked"
            ),
        }
    }

    /// What to write instead.
    pub fn fix(&self) -> &'static str {
        match self {
            Fault::UnterminatedGroup => {
                "Close the group with `)`, or write `\\(` to match a parenthesis."
            }
            Fault::UnmatchedParen => "Remove the `)`, or write `\\)` to match a parenthesis.",
            Fault::NothingToRepeat => {
                "A quantifier (`*`, `+`, `?`, `{n}`) repeats the atom before it; write `\\` before it to match the character itself."
            }
            Fault::InvalidGroup => {
                "`(?` starts `(?:...)`, `(?=...)`, `(?!...)`, `(?<=...)`, `(?<!...)` or a named group `(?<name>...)`; write `\\(` or `\\?` to match the character."
            }
            Fault::InvalidGroupName => {
                "A group name starts with a letter, `$` or `_` and goes on with letters, digits, `$` or `_`, closed by `>`."
            }
            Fault::DuplicateGroupName(_) => "Give each named group its own name.",
            Fault::InvalidNamedReference => {
                "In a pattern with named groups, `\\k` is a reference written `\\k<name>`."
            }
            Fault::MissingNamedGroup(_) => "Name a group the pattern defines with `(?<name>...)`.",
            Fault::UnterminatedClass => {
                "Close the class with `]`, or write `\\[` to match a bracket."
            }
            Fault::RangeOutOfOrder => {
                "A range `a-z` goes from the lower character to the higher; write `\\-` to match a hyphen."
            }
            Fault::TrailingBackslash => "Write `\\` to match a backslash.",
            Fault::QuantifierOutOfOrder => "Write the smaller number first: `{min,max}`.",
            Fault::QuantifiedLookbehind => "Remove the quantifier after the lookbehind.",
            Fault::NamedEscapeInClass => "Remove the `\\k` from the class.",
            Fault::Dependent => {
                "Put the escaped text where any characters are matched literally, outside a character class range, a `{}` quantifier, a group name and the character after a `\\`."
            }
            Fault::CannotCheck(_) => {
                "Wrap the outside pattern in `(?:...)`, or build the whole pattern from constants in one place."
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    Unit(u16),
    Esc,
    /// A `regex.Pattern` made elsewhere, by its index in `Parser::opaque`.
    Opaque(usize),
}

/// Check the pattern the pieces spell. `Ok` when it compiles whatever text
/// each escaped run holds.
pub fn validate(segs: &[Seg]) -> Result<(), Invalid> {
    let has_esc = segs.iter().any(|s| matches!(s, Seg::Escaped));
    let mut toks = Vec::new();
    let mut empty = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for s in segs {
        match s {
            Seg::Opaque(n) => {
                toks.push(Tok::Opaque(names.len()));
                empty.push(Tok::Opaque(names.len()));
                names.push(n.clone());
            }
            Seg::Text(t) => {
                for u in t.encode_utf16() {
                    toks.push(Tok::Unit(u));
                    empty.push(Tok::Unit(u));
                }
            }
            Seg::Escaped => toks.push(Tok::Esc),
        }
    }
    // A pattern made elsewhere may name groups and write `\k<name>`; so may
    // the rest. Either side can then break the other, so a pattern holding
    // one is read only where neither names a group nor writes `\k`.
    if let Some(first) = toks.iter().position(|t| matches!(t, Tok::Opaque(_))) {
        if scan_named(&toks) || writes_k(&toks) {
            let Tok::Opaque(i) = toks[first] else { unreachable!() };
            let p = Parser::new(&toks, &names);
            return Err(Invalid {
                fault: Fault::CannotCheck(names[i].clone()),
                position: p.pos(first),
            });
        }
    }
    Parser::new(&empty, &names).run()?;
    if has_esc {
        Parser::new(&toks, &names).run()?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Atom,
    Assertion,
    Lookbehind,
}

#[derive(Clone, Copy)]
enum ClassAtom {
    Char(u32),
    Set,
    Esc,
}

struct Parser<'a> {
    t: &'a [Tok],
    opaque: &'a [String],
    i: usize,
    named: bool,
    names: Vec<String>,
    refs: Vec<(String, usize)>,
}

fn is_digit(t: Option<Tok>) -> bool {
    matches!(t, Some(Tok::Unit(u)) if (b'0' as u16..=b'9' as u16).contains(&u))
}

fn hex_val(t: Option<Tok>) -> Option<u32> {
    match t {
        Some(Tok::Unit(u)) if u < 128 => (u as u8 as char).to_digit(16),
        _ => None,
    }
}

fn is_ascii_letter(t: Option<Tok>) -> bool {
    matches!(t, Some(Tok::Unit(u)) if u < 128 && (u as u8).is_ascii_alphabetic())
}

impl<'a> Parser<'a> {
    fn new(t: &'a [Tok], opaque: &'a [String]) -> Self {
        let named = scan_named(t);
        Parser {
            t,
            opaque,
            i: 0,
            named,
            names: Vec::new(),
            refs: Vec::new(),
        }
    }

    fn peek(&self) -> Option<Tok> {
        self.t.get(self.i).copied()
    }

    fn at(&self, j: usize) -> Option<Tok> {
        self.t.get(j).copied()
    }

    fn is(&self, j: usize, c: char) -> bool {
        self.at(j) == Some(Tok::Unit(c as u16))
    }

    /// The position of token `j` in characters: a surrogate pair is one
    /// character, and an escaped run is none.
    fn pos(&self, j: usize) -> usize {
        let mut n = 0;
        let mut k = 0;
        while k < j.min(self.t.len()) {
            match self.t[k] {
                Tok::Esc | Tok::Opaque(_) => {}
                Tok::Unit(u) => {
                    let pair = (0xD800..0xDC00).contains(&u)
                        && matches!(self.t.get(k + 1), Some(Tok::Unit(v)) if (0xDC00..0xE000).contains(v));
                    n += 1;
                    if pair {
                        k += 1;
                    }
                }
            }
            k += 1;
        }
        n
    }

    /// A pattern made elsewhere at `j`, where it cannot be read.
    fn opaque_err<T>(&self, j: usize) -> Result<T, Invalid> {
        let name = match self.at(j) {
            Some(Tok::Opaque(i)) => self.opaque[i].clone(),
            _ => String::new(),
        };
        self.err(Fault::CannotCheck(name), j)
    }

    fn err<T>(&self, fault: Fault, j: usize) -> Result<T, Invalid> {
        Err(Invalid {
            fault,
            position: self.pos(j),
        })
    }

    fn run(mut self) -> Result<(), Invalid> {
        self.disjunction(0)?;
        if self.peek().is_some() {
            // Only a `)` at the top stops a disjunction early.
            return self.err(Fault::UnmatchedParen, self.i);
        }
        if self.named {
            for (name, at) in &self.refs {
                if !self.names.contains(name) {
                    return Err(Invalid {
                        fault: Fault::MissingNamedGroup(name.clone()),
                        position: self.pos(*at),
                    });
                }
            }
        }
        Ok(())
    }

    fn disjunction(&mut self, depth: usize) -> Result<(), Invalid> {
        loop {
            self.alternative(depth)?;
            if self.is(self.i, '|') {
                self.i += 1;
                continue;
            }
            return Ok(());
        }
    }

    fn alternative(&mut self, depth: usize) -> Result<(), Invalid> {
        loop {
            let start = self.i;
            let kind = match self.peek() {
                None => return Ok(()),
                Some(Tok::Unit(u)) if u == b'|' as u16 => return Ok(()),
                Some(Tok::Unit(u)) if u == b')' as u16 => {
                    if depth == 0 {
                        return self.err(Fault::UnmatchedParen, start);
                    }
                    return Ok(());
                }
                Some(Tok::Unit(u)) if u == b'^' as u16 || u == b'$' as u16 => {
                    self.i += 1;
                    Kind::Assertion
                }
                Some(Tok::Unit(u)) if u == b'\\' as u16 => self.atom_escape()?,
                Some(Tok::Unit(u)) if u == b'(' as u16 => self.group(depth)?,
                Some(Tok::Unit(u)) if u == b'[' as u16 => {
                    self.class()?;
                    Kind::Atom
                }
                Some(Tok::Unit(u)) if u == b'*' as u16 || u == b'+' as u16 || u == b'?' as u16 => {
                    return self.err(Fault::NothingToRepeat, start);
                }
                Some(Tok::Opaque(_)) => return self.opaque_err(start),
                Some(Tok::Unit(u)) if u == b'{' as u16 => {
                    if self.interval(start)?.is_some() {
                        return self.err(Fault::NothingToRepeat, start);
                    }
                    self.i += 1;
                    Kind::Atom
                }
                Some(_) => {
                    self.i += 1;
                    Kind::Atom
                }
            };
            self.quantifier(kind)?;
        }
    }

    /// A quantifier after an atom of `kind`, if one follows, and the lazy
    /// `?` after it. A second quantifier is "nothing to repeat".
    fn quantifier(&mut self, kind: Kind) -> Result<(), Invalid> {
        let q = self.i;
        if !self.quantifier_here()? {
            return Ok(());
        }
        match kind {
            Kind::Assertion => return self.err(Fault::NothingToRepeat, q),
            Kind::Lookbehind => return self.err(Fault::QuantifiedLookbehind, q),
            Kind::Atom => {}
        }
        if self.is(self.i, '{') {
            let (min, max, end) = self.interval(self.i)?.expect("checked above");
            if let Some(max) = max {
                if min > max {
                    return self.err(Fault::QuantifierOutOfOrder, q);
                }
            }
            self.i = end;
        } else {
            self.i += 1;
        }
        if self.is(self.i, '?') {
            self.i += 1;
        }
        let next = self.i;
        if self.quantifier_here()? {
            return self.err(Fault::NothingToRepeat, next);
        }
        Ok(())
    }

    fn quantifier_here(&self) -> Result<bool, Invalid> {
        if self.is(self.i, '*') || self.is(self.i, '+') || self.is(self.i, '?') {
            return Ok(true);
        }
        if self.is(self.i, '{') {
            return Ok(self.interval(self.i)?.is_some());
        }
        Ok(false)
    }

    /// `{n}`, `{n,}` or `{n,m}` starting at `j`, as `(min, max, end)`, with
    /// each number clamped the way the engine clamps it. `None` when the
    /// braces are not a quantifier, which makes `{` a literal.
    #[allow(clippy::type_complexity)]
    fn interval(&self, j: usize) -> Result<Option<(u64, Option<u64>, usize)>, Invalid> {
        const CAP: u64 = i32::MAX as u64;
        // An escaped run inside the braces holds digits and commas or ends
        // the quantifier: `regex.escape` writes `}` as `\}`. It can make a
        // quantifier only when digits and commas lead from it to a `}`.
        let after_escape = |k: usize| -> Result<Option<(u64, Option<u64>, usize)>, Invalid> {
            let mut m = k + 1;
            while matches!(self.at(m), Some(Tok::Unit(u)) if u == b',' as u16 || (b'0' as u16..=b'9' as u16).contains(&u))
            {
                m += 1;
            }
            match self.at(m) {
                Some(Tok::Unit(u)) if u == b'}' as u16 => self.err(Fault::Dependent, k),
                Some(Tok::Esc) => self.err(Fault::Dependent, k),
                _ => Ok(None),
            }
        };
        let mut k = j + 1;
        if self.at(k) == Some(Tok::Esc) {
            return after_escape(k);
        }
        let digits = |k: &mut usize| -> Result<Option<u64>, Invalid> {
            let mut v: Option<u64> = None;
            loop {
                match self.at(*k) {
                    Some(Tok::Esc) => return self.err(Fault::Dependent, *k),
                    t if is_digit(t) => {
                        let Some(Tok::Unit(u)) = t else { unreachable!() };
                        let d = (u - b'0' as u16) as u64;
                        v = Some((v.unwrap_or(0) * 10 + d).min(CAP));
                        *k += 1;
                    }
                    _ => return Ok(v),
                }
            }
        };
        let Some(min) = (match digits(&mut k) {
            Err(Invalid { fault: Fault::Dependent, .. }) => return after_escape(k),
            other => other?,
        }) else {
            return Ok(None);
        };
        match self.at(k) {
            Some(Tok::Esc) => after_escape(k),
            Some(Tok::Unit(u)) if u == b'}' as u16 => Ok(Some((min, Some(min), k + 1))),
            Some(Tok::Unit(u)) if u == b',' as u16 => {
                k += 1;
                let max = match digits(&mut k) {
                    Err(Invalid { fault: Fault::Dependent, .. }) => return after_escape(k),
                    other => other?,
                };
                match self.at(k) {
                    Some(Tok::Esc) => after_escape(k),
                    Some(Tok::Unit(u)) if u == b'}' as u16 => Ok(Some((min, max, k + 1))),
                    _ => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    /// An escape outside a class, at a `\`.
    fn atom_escape(&mut self) -> Result<Kind, Invalid> {
        let start = self.i;
        let c = match self.at(start + 1) {
            None => return self.err(Fault::TrailingBackslash, start),
            Some(Tok::Esc) => return self.err(Fault::Dependent, start + 1),
            Some(Tok::Opaque(_)) => return self.opaque_err(start + 1),
            Some(Tok::Unit(u)) => u,
        };
        self.i = start + 2;
        let ch = if c < 128 { c as u8 as char } else { '\u{FFFF}' };
        match ch {
            'b' | 'B' => Ok(Kind::Assertion),
            'k' if self.named => {
                if !self.is(self.i, '<') {
                    return self.err(Fault::InvalidNamedReference, start);
                }
                let (name, end) = self.group_name(self.i + 1)?;
                self.refs.push((name, start));
                self.i = end;
                Ok(Kind::Atom)
            }
            // `\c` before a letter is a control character; before anything
            // else it is a backslash, and the `c` is read on its own.
            'c' => {
                if is_ascii_letter(self.peek()) {
                    self.i += 1;
                } else {
                    self.i = start + 1;
                }
                Ok(Kind::Atom)
            }
            'x' => {
                if hex_val(self.at(self.i)).is_some() && hex_val(self.at(self.i + 1)).is_some() {
                    self.i += 2;
                }
                Ok(Kind::Atom)
            }
            'u' => {
                if (0..4).all(|d| hex_val(self.at(self.i + d)).is_some()) {
                    self.i += 4;
                }
                Ok(Kind::Atom)
            }
            // A back reference, an octal escape or a digit: each is valid,
            // and the digits after the first read as atoms either way.
            _ => Ok(Kind::Atom),
        }
    }

    /// A group, at a `(`.
    fn group(&mut self, depth: usize) -> Result<Kind, Invalid> {
        let start = self.i;
        let mut kind = Kind::Atom;
        if self.is(start + 1, '?') {
            match self.at(start + 2) {
                Some(Tok::Esc) => return self.err(Fault::Dependent, start + 2),
                Some(Tok::Unit(u)) if u == b':' as u16 => {
                    // `(?:` around a pattern made elsewhere, and nothing else:
                    // a valid pattern in a non-capturing group is one atom.
                    if matches!(self.at(start + 3), Some(Tok::Opaque(_))) && self.is(start + 4, ')') {
                        self.i = start + 5;
                        return Ok(Kind::Atom);
                    }
                    self.i = start + 3;
                }
                Some(Tok::Unit(u)) if u == b'=' as u16 || u == b'!' as u16 => {
                    self.i = start + 3;
                }
                Some(Tok::Unit(u)) if u == b'<' as u16 => {
                    if self.is(start + 3, '=') || self.is(start + 3, '!') {
                        kind = Kind::Lookbehind;
                        self.i = start + 4;
                    } else {
                        let (name, end) = self.group_name(start + 3)?;
                        if self.names.contains(&name) {
                            return self.err(Fault::DuplicateGroupName(name), start);
                        }
                        self.names.push(name);
                        self.i = end;
                    }
                }
                _ => return self.err(Fault::InvalidGroup, start),
            }
        } else {
            self.i = start + 1;
        }
        self.disjunction(depth + 1)?;
        if !self.is(self.i, ')') {
            return self.err(Fault::UnterminatedGroup, start);
        }
        self.i += 1;
        Ok(kind)
    }

    /// A group name from `j` to its `>`, decoded, and the position after the
    /// `>`. ASCII is held to the grammar; any other character is accepted,
    /// so a name the engine takes is never refused here.
    fn group_name(&self, j: usize) -> Result<(String, usize), Invalid> {
        let mut k = j;
        let mut name = String::new();
        let bad = |k: usize| self.err(Fault::InvalidGroupName, k);
        loop {
            let unit = match self.at(k) {
                None => return bad(k),
                Some(Tok::Esc) => return self.err(Fault::Dependent, k),
                Some(Tok::Opaque(_)) => return self.opaque_err(k),
                Some(Tok::Unit(u)) => u,
            };
            if unit == b'>' as u16 {
                if name.is_empty() {
                    return bad(k);
                }
                return Ok((name, k + 1));
            }
            let (cp, next) = if unit == b'\\' as u16 {
                if !self.is(k + 1, 'u') {
                    return bad(k);
                }
                if self.is(k + 2, '{') {
                    let mut v: u32 = 0;
                    let mut m = k + 3;
                    let mut any = false;
                    while let Some(h) = hex_val(self.at(m)) {
                        v = v.saturating_mul(16).saturating_add(h);
                        any = true;
                        m += 1;
                    }
                    if !any || !self.is(m, '}') || v > 0x10FFFF {
                        return bad(k);
                    }
                    (v, m + 1)
                } else if (0..4).all(|d| hex_val(self.at(k + 2 + d)).is_some()) {
                    let v = (0..4).fold(0, |a, d| a * 16 + hex_val(self.at(k + 2 + d)).unwrap());
                    (v, k + 6)
                } else {
                    return bad(k);
                }
            } else {
                (unit as u32, k + 1)
            };
            if cp < 128 {
                let c = cp as u8 as char;
                let ok = c == '$'
                    || c == '_'
                    || c.is_ascii_alphabetic()
                    || (!name.is_empty() && c.is_ascii_digit());
                if !ok {
                    return bad(k);
                }
                name.push(c);
            } else {
                name.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
            }
            k = next;
        }
    }

    /// A character class, at a `[`.
    fn class(&mut self) -> Result<(), Invalid> {
        let start = self.i;
        self.i += 1;
        if self.is(self.i, '^') {
            self.i += 1;
        }
        loop {
            match self.peek() {
                None => return self.err(Fault::UnterminatedClass, start),
                Some(Tok::Unit(u)) if u == b']' as u16 => {
                    self.i += 1;
                    return Ok(());
                }
                _ => {}
            }
            let first_at = self.i;
            let first = self.class_atom()?;
            let is_range = self.is(self.i, '-')
                && self.at(self.i + 1).is_some()
                && !self.is(self.i + 1, ']');
            if !is_range {
                continue;
            }
            self.i += 1;
            let second_at = self.i;
            let second = self.class_atom()?;
            match (first, second) {
                (ClassAtom::Esc, _) => return self.err(Fault::Dependent, first_at),
                (_, ClassAtom::Esc) => return self.err(Fault::Dependent, second_at),
                (ClassAtom::Char(a), ClassAtom::Char(b)) if a > b => {
                    return self.err(Fault::RangeOutOfOrder, first_at)
                }
                _ => {}
            }
        }
    }

    fn class_atom(&mut self) -> Result<ClassAtom, Invalid> {
        let start = self.i;
        let unit = match self.peek() {
            None => return self.err(Fault::UnterminatedClass, start),
            Some(Tok::Esc) => {
                self.i += 1;
                return Ok(ClassAtom::Esc);
            }
            Some(Tok::Opaque(_)) => return self.opaque_err(start),
            Some(Tok::Unit(u)) => u,
        };
        if unit != b'\\' as u16 {
            self.i += 1;
            return Ok(ClassAtom::Char(unit as u32));
        }
        let c = match self.at(start + 1) {
            None => return self.err(Fault::TrailingBackslash, start),
            Some(Tok::Esc) => return self.err(Fault::Dependent, start + 1),
            Some(Tok::Opaque(_)) => return self.opaque_err(start + 1),
            Some(Tok::Unit(u)) => u,
        };
        self.i = start + 2;
        if c >= 128 {
            return Ok(ClassAtom::Char(c as u32));
        }
        let ch = c as u8 as char;
        Ok(match ch {
            'd' | 'D' | 'w' | 'W' | 's' | 'S' => ClassAtom::Set,
            'b' => ClassAtom::Char(8),
            'f' => ClassAtom::Char(12),
            'n' => ClassAtom::Char(10),
            'r' => ClassAtom::Char(13),
            't' => ClassAtom::Char(9),
            'v' => ClassAtom::Char(11),
            'k' if self.named => return self.err(Fault::NamedEscapeInClass, start),
            'c' => match self.peek() {
                Some(Tok::Unit(u))
                    if u < 128 && ((u as u8).is_ascii_alphanumeric() || u == b'_' as u16) =>
                {
                    self.i += 1;
                    ClassAtom::Char((u % 32) as u32)
                }
                _ => {
                    self.i = start + 1;
                    ClassAtom::Char(b'\\' as u32)
                }
            },
            'x' => match (hex_val(self.at(self.i)), hex_val(self.at(self.i + 1))) {
                (Some(a), Some(b)) => {
                    self.i += 2;
                    ClassAtom::Char(a * 16 + b)
                }
                _ => ClassAtom::Char(b'x' as u32),
            },
            'u' => {
                if (0..4).all(|d| hex_val(self.at(self.i + d)).is_some()) {
                    let v = (0..4).fold(0, |a, d| a * 16 + hex_val(self.at(self.i + d)).unwrap());
                    self.i += 4;
                    ClassAtom::Char(v)
                } else {
                    ClassAtom::Char(b'u' as u32)
                }
            }
            '0'..='7' => {
                let octal = |t: Option<Tok>| match t {
                    Some(Tok::Unit(u)) if (b'0' as u16..=b'7' as u16).contains(&u) => {
                        Some((u - b'0' as u16) as u32)
                    }
                    _ => None,
                };
                let first = (c - b'0' as u16) as u32;
                let mut v = first;
                if let Some(d) = octal(self.peek()) {
                    v = v * 8 + d;
                    self.i += 1;
                    if first <= 3 {
                        if let Some(d) = octal(self.peek()) {
                            v = v * 8 + d;
                            self.i += 1;
                        }
                    }
                }
                ClassAtom::Char(v)
            }
            _ => ClassAtom::Char(c as u32),
        })
    }
}

/// Whether the pattern writes `\k` anywhere, in a class or not.
fn writes_k(t: &[Tok]) -> bool {
    let is = |j: usize, c: char| t.get(j) == Some(&Tok::Unit(c as u16));
    let mut i = 0;
    while i < t.len() {
        if is(i, '\\') {
            if is(i + 1, 'k') {
                return true;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    false
}

/// Whether the pattern holds a named group anywhere, outside a class and not
/// escaped: the engine reads `\k` as a reference only then.
fn scan_named(t: &[Tok]) -> bool {
    let is = |j: usize, c: char| t.get(j) == Some(&Tok::Unit(c as u16));
    let mut i = 0;
    let mut in_class = false;
    while i < t.len() {
        if is(i, '\\') {
            i += 2;
            continue;
        }
        if in_class {
            if is(i, ']') {
                in_class = false;
            }
        } else if is(i, '[') {
            in_class = true;
        } else if is(i, '(') && is(i + 1, '?') && is(i + 2, '<') && !is(i + 3, '=') && !is(i + 3, '!')
        {
            return true;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(p: &str) -> Result<(), Fault> {
        validate(&[Seg::Text(p.to_string())]).map_err(|e| e.fault)
    }

    /// Each pattern with what V8 (Node 22) answers for `new RegExp(p)`:
    /// `None` where it compiles, the fault where it throws. Every row was
    /// run in node.
    #[test]
    fn patterns_are_judged_as_the_engine_judges_them() {
        use Fault::*;
        let rows: &[(&str, Option<Fault>)] = &[
            ("abc", None),
            ("^[0-9A-Fa-f][0-9A-Fa-f]$", None),
            ("\\s+", None),
            ("[^@\\s]+@[^@\\s]+\\.[^@\\s]{2,}$", None),
            ("(", Some(UnterminatedGroup)),
            (")", Some(UnmatchedParen)),
            ("a)", Some(UnmatchedParen)),
            ("(?:", Some(UnterminatedGroup)),
            ("(?<=", Some(UnterminatedGroup)),
            ("(?", Some(InvalidGroup)),
            ("(?i:a)", Some(InvalidGroup)),
            ("(?-i:a)", Some(InvalidGroup)),
            ("()", None),
            ("(|)", None),
            ("*", Some(NothingToRepeat)),
            ("a|*", Some(NothingToRepeat)),
            ("x**", Some(NothingToRepeat)),
            ("a**?", Some(NothingToRepeat)),
            ("a?*", Some(NothingToRepeat)),
            ("a??", None),
            ("a???", Some(NothingToRepeat)),
            ("a{1}{2}", Some(NothingToRepeat)),
            ("{1}", Some(NothingToRepeat)),
            ("{", None),
            ("}", None),
            ("]", None),
            ("a{", None),
            ("a{,5}", None),
            ("a*{", None),
            ("x{2,3}?{", None),
            ("a{2,1}", Some(QuantifierOutOfOrder)),
            ("a{99999999999,1}", Some(QuantifierOutOfOrder)),
            ("a{2147483648,2147483647}", None),
            ("^*", Some(NothingToRepeat)),
            ("^?", Some(NothingToRepeat)),
            ("$+", Some(NothingToRepeat)),
            ("\\b+", Some(NothingToRepeat)),
            ("\\B{2}", Some(NothingToRepeat)),
            ("(?=a)*", None),
            ("(?=a)+?", None),
            ("(?!a){2}", None),
            ("(?<=a)*", Some(QuantifiedLookbehind)),
            ("(?<!a)?", Some(QuantifiedLookbehind)),
            ("(?<=a){1}", Some(QuantifiedLookbehind)),
            ("\\", Some(TrailingBackslash)),
            ("[\\", Some(TrailingBackslash)),
            ("[a", Some(UnterminatedClass)),
            ("[]", None),
            ("[^]", None),
            ("[]a]", None),
            ("[z-a]", Some(RangeOutOfOrder)),
            ("[\\d-z]", None),
            ("[a-\\d]", None),
            ("[\\w-\\d]", None),
            ("[--a]", None),
            ("[a--]", Some(RangeOutOfOrder)),
            ("[😀-a]", Some(RangeOutOfOrder)),
            ("[\\c]", None),
            ("[\\c1]", None),
            ("[\\c_-a]", None),
            ("[\\c-a]", Some(RangeOutOfOrder)),
            ("[\\c-]", None),
            ("[a-\\c]", Some(RangeOutOfOrder)),
            ("[\\c*-a]", None),
            ("[\\8-\\7]", Some(RangeOutOfOrder)),
            ("[\\0-\\1]", None),
            ("[\\09-1]", Some(RangeOutOfOrder)),
            ("[\\400-\\401]", Some(RangeOutOfOrder)),
            ("[\\37-\\40]", None),
            ("[\\xg-a]", Some(RangeOutOfOrder)),
            ("[\\x-a]", Some(RangeOutOfOrder)),
            ("[\\u12-a]", None),
            ("\\u{41}", None),
            ("\\x4", None),
            ("\\c1", None),
            ("\\c", None),
            ("\\8", None),
            ("\\k", None),
            ("\\k<a>", None),
            ("\\k<a", None),
            ("(?<n>a)\\k", Some(InvalidNamedReference)),
            ("(?<n>a)\\k<m>", Some(MissingNamedGroup("m".into()))),
            ("(?<n>a)\\k<n", Some(InvalidGroupName)),
            ("(?<a>x)\\k<a", Some(InvalidGroupName)),
            ("(?<n>a)[\\k]", Some(NamedEscapeInClass)),
            ("(?<a>x)(?<b>y)\\k<b>", None),
            (" (?<a>.)\\k<a>", None),
            ("(?<1>a)", Some(InvalidGroupName)),
            ("(?<a", Some(InvalidGroupName)),
            ("(?<a>", Some(UnterminatedGroup)),
            ("(?<$_a1>x)", None),
            ("(?<a-b>x)", Some(InvalidGroupName)),
            ("(?<é>x)", None),
            ("(?<\\u0061>x)\\k<a>", None),
            ("(?<\\u{61}>x)", None),
            ("(?<a>x)(?<a>y)", Some(DuplicateGroupName("a".into()))),
            ("(?<a>x)|(?<a>y)", Some(DuplicateGroupName("a".into()))),
        ];
        for (p, want) in rows {
            assert_eq!(check(p).err(), want.clone(), "pattern {p:?}");
        }
    }

    #[test]
    fn the_position_counts_characters() {
        let e = validate(&[Seg::Text("é😀(".to_string())]).unwrap_err();
        assert_eq!((e.fault, e.position), (Fault::UnterminatedGroup, 2));
    }

    fn with_escape(before: &str, after: &str) -> Result<(), Fault> {
        validate(&[Seg::Text(before.into()), Seg::Escaped, Seg::Text(after.into())])
            .map_err(|e| e.fault)
    }

    /// An escaped run is any run of literal atoms, the empty one included.
    #[test]
    fn an_escaped_run_is_judged_for_every_text() {
        use Fault::*;
        assert_eq!(with_escape("^", "$"), Ok(()));
        assert_eq!(with_escape("(", ")+"), Ok(()));
        assert_eq!(with_escape("[", "]"), Ok(()));
        assert_eq!(with_escape("a", "{2}"), Ok(()));
        // Empty, the `*` has nothing to repeat.
        assert_eq!(with_escape("", "*"), Err(NothingToRepeat));
        assert_eq!(with_escape("\\", ""), Err(TrailingBackslash));
        assert_eq!(with_escape("\\", "x"), Err(Dependent));
        assert_eq!(with_escape("[a-", "]"), Err(Dependent));
        assert_eq!(with_escape("[", "-z]"), Err(Dependent));
        assert_eq!(with_escape("a{", "}"), Err(Dependent));
        assert_eq!(with_escape("a{1", ",2}"), Err(Dependent));
        // No `}` can follow, so the brace is a literal for every text.
        assert_eq!(with_escape("a{", ""), Ok(()));
        assert_eq!(with_escape("a{", "x}"), Ok(()));
        // Read empty first, these two fail before the run is placed.
        assert_eq!(with_escape("(?", ")"), Err(InvalidGroup));
        assert_eq!(with_escape("(?<", ">x)"), Err(InvalidGroupName));
        assert_eq!(with_escape("(?<a", ">x)"), Err(Dependent));
        assert_eq!(with_escape("(", ""), Err(UnterminatedGroup));
    }

    fn with_opaque(before: &str, after: &str) -> Result<(), Fault> {
        validate(&[Seg::Text(before.into()), Seg::Opaque("p".into()), Seg::Text(after.into())])
            .map_err(|e| e.fault)
    }

    /// A pattern made elsewhere is read only alone in `(?:` and `)`, in a
    /// pattern that names no group and writes no `\k`.
    #[test]
    fn a_pattern_made_elsewhere_is_read_only_inside_a_group() {
        let cannot = Err(Fault::CannotCheck("p".into()));
        assert_eq!(with_opaque("", ""), cannot);
        assert_eq!(with_opaque("^", "$"), cannot);
        assert_eq!(with_opaque("(", ")"), cannot);
        assert_eq!(with_opaque("^(?:", ")+$"), Ok(()));
        assert_eq!(with_opaque("(?:", ")|x"), Ok(()));
        assert_eq!(with_opaque("(?<n>a)(?:", ")"), cannot);
        assert_eq!(with_opaque("(?:", ")\\k"), cannot);
        // The rest is still read.
        assert_eq!(with_opaque("(?:", ")(").map_err(|f| matches!(f, Fault::UnterminatedGroup)), Err(true));
    }
}
