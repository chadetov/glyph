//! Remap `tsc` diagnostics back onto Glyph source.
//!
//! `glyph build --check` type-checks the emitted TypeScript with `tsc`, which
//! reports errors at positions in the generated `.ts`. The emitter's source
//! map records the `.ts` byte range of every declaration, statement and
//! expression it rendered; here we parse `tsc`'s output, find the innermost
//! range containing each error's position, and re-render the message against
//! that Glyph span with an ariadne caret. A wrong argument lands on the
//! argument and a misspelt member on the member access, not on the whole
//! enclosing statement (G285).
//!
//! Errors we can't attribute to a generated module (a stdlib `.ts`, an
//! unparseable line, a trailing "Found N errors." summary) pass through
//! verbatim, so nothing is ever dropped.

use indexmap::IndexMap;

use glyph_ast::Span;
use glyph_emit::{MappedKind, MappedRange};

use crate::diagnostic::{Diagnostic, Pos, Range};
use crate::render::render_tsc_error;

/// The per-module data needed to remap a `tsc` error: the emitted file's path
/// (to match `tsc`'s output), the Glyph source (to render against), the emitted
/// TypeScript (to turn a line/col into a byte offset), and the source map.
#[derive(Debug, Clone)]
pub struct ModuleMap {
    /// The emitted `.ts` path relative to the out dir, e.g. `main.ts`.
    pub ts_rel: String,
    /// The Glyph source path shown in the rendered diagnostic.
    pub glyph_path: String,
    /// The Glyph source text.
    pub glyph_source: String,
    /// The emitted TypeScript text.
    pub ts_source: String,
    /// The emitter's ranges into `ts_source`, sorted by start (see
    /// `glyph_emit::EmitOutput::source_map`).
    pub source_map: Vec<MappedRange>,
}

/// Where a `tsc` position lands in the Glyph source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mapped {
    /// The innermost Glyph construct whose emitted code contains the position.
    span: Span,
    /// Whether `span` is an expression. When it is not, the position fell in
    /// code the emitter wrote around the author's expressions (a hoisted
    /// temporary, a `switch` the `match` lowered to), and the span is the
    /// statement or declaration that code belongs to.
    exact: bool,
    /// The innermost statement or declaration containing the position, for
    /// a note that reads the construct around the error rather than the one
    /// piece of it `tsc` pointed at.
    statement: Span,
}

impl ModuleMap {
    /// Map a 1-based `(line, col)` in the emitted `.ts` onto Glyph source: the
    /// innermost source-map range containing that byte offset. `None` when no
    /// range contains it (an import header the emitter added).
    fn span_for(&self, line: usize, col: usize) -> Option<Mapped> {
        let offset = line_col_to_byte(&self.ts_source, line, col);
        let innermost = |want: &dyn Fn(MappedKind) -> bool| {
            // Ranges nest, so among those containing the offset the shortest is
            // the innermost; on a tie the later one in start order is nested
            // inside the earlier.
            let mut best: Option<MappedRange> = None;
            for r in &self.source_map {
                if r.start <= offset && offset < r.end && want(r.kind) {
                    // `<=`, so a later range of equal length replaces an
                    // earlier one: it starts no earlier and is nested in it.
                    if best.is_none_or(|b| r.end - r.start <= b.end - b.start) {
                        best = Some(*r);
                    }
                }
            }
            best
        };
        let finest = innermost(&|_| true)?;
        let statement = innermost(&|k| k != MappedKind::Expr).map_or(finest.span, |r| r.span);
        Some(Mapped {
            span: finest.span,
            exact: finest.kind == MappedKind::Expr,
            statement,
        })
    }
}

/// The `is`-narrowing note (G98).
///
/// `match row[col] { is string => Some(row[col]), else => None }` is a `tsc`
/// error, not a Glyph one, and the message it produces (`Type 'Option<unknown>'
/// is not assignable to type 'Option<string>'`) points at the whole match and
/// says nothing about why. The rule is that `is` narrows the *binding* it
/// matches on; an arm that re-reads the scrutinee instead of using the bound
/// name gets the unnarrowed type back.
///
/// A note rather than a check. The detectable condition has a legitimate
/// counterexample (`match f() { is string => "yes", else => "no" }` tests the
/// type without using the value), so a check would fire on correct code. A note
/// attached to a failure that already happened cannot.
fn is_narrowing_note(code: &str, glyph_source: &str, span: Span) -> Option<&'static str> {
    if code != "TS2322" {
        return None;
    }
    let start = (span.start as usize).min(glyph_source.len());
    let end = (span.end as usize).min(glyph_source.len());
    let text = glyph_source.get(start..end)?;
    if !text.contains("match") {
        return None;
    }
    let has_is_arm = text.lines().any(|l| {
        let l = l.trim_start();
        l.starts_with("is ") && l.contains("=>")
    });
    has_is_arm.then_some(
        "`is` narrows the binding it matches on, not the expression behind it. An arm \
         that re-reads the scrutinee (`row[col]` again rather than the bound name) sees \
         the unnarrowed type. Bind it first: `let v = row[col]`, then `match v`.",
    )
}

/// The stable name `tsc` output uses for the runtime a build stages into its
/// output, in place of the directory it was staged in (G914).
pub const RUNTIME_NAME: &str = "<glyph-runtime>";

/// Rewrite every path under the throwaway build directory `out` in `tsc`'s
/// output so no output depends on where that directory was (G914).
///
/// `glyph check` builds into a temp directory named by its process id, and
/// `tsc` names files there in two spellings: relative to the working
/// directory (`../../var/folders/../glyph-check-scratch-86340-0/x.ts`) and
/// absolute, inside a message (`Module '"/var/../glyph-check-scratch-86433-0/ui"'`).
/// Either way a run of the same program printed different bytes, in the JSON
/// `file` field, the message and the text output. A path into the staged
/// runtime is written under [`RUNTIME_NAME`] (`<glyph-runtime>/internal/react.ts`),
/// and any other path under `out` is written relative to it, which is where
/// the emitted module sits relative to the project (`generic_component.ts`,
/// `ui`). The temp directory may be spelled through a symlink (`/var` and
/// `/private/var` on macOS), so both spellings are rewritten. A path outside
/// `out` is left as `tsc` printed it.
///
/// `tsc` runs in the working directory of `glyph`, and when that directory
/// shares a parent with `out` it names a file there as `../glyph-check-scratch-16305-0/x.ts`,
/// with no spelling of the temp directory in it. Each relative path that ends
/// in the directory's name is resolved against the working directory and
/// rewritten when it lands on `out`.
pub fn relativize_build_paths(raw: &str, out: &std::path::Path) -> String {
    match std::env::current_dir() {
        Ok(cwd) => relativize_build_paths_from(raw, out, &cwd),
        Err(_) => relativize_absolute_spellings(raw, out),
    }
}

/// [`relativize_build_paths`] with `tsc`'s working directory given.
fn relativize_build_paths_from(raw: &str, out: &std::path::Path, cwd: &std::path::Path) -> String {
    relativize_absolute_spellings(&replace_relative_spellings(raw, out, cwd), out)
}

/// The pass of [`relativize_build_paths`] over the spellings that name the
/// temp directory itself: absolute, or a `../` chain up to the root.
fn relativize_absolute_spellings(raw: &str, out: &std::path::Path) -> String {
    let mut needles: Vec<String> = Vec::new();
    let mut push = |p: &std::path::Path| {
        let text = p.to_string_lossy().replace('\\', "/");
        let text = text.trim_end_matches('/').trim_start_matches('/').to_string();
        if !text.is_empty() && !needles.contains(&text) {
            needles.push(text);
        }
    };
    if let Ok(canon) = out.canonicalize() {
        push(&canon);
    }
    push(out);
    // The longer spelling first: `/private/var/x` holds `var/x` inside it.
    needles.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let mut text = raw.to_string();
    for needle in &needles {
        text = replace_build_prefix(&text, needle);
    }
    text
}

/// [`relativize_build_paths`] over the text a structured `tsc` diagnostic
/// carries: its file, message, help and note.
pub fn relativize_diagnostic(mut d: Diagnostic, out: &std::path::Path) -> Diagnostic {
    d.file = relativize_build_paths(&d.file, out);
    d.message = relativize_build_paths(&d.message, out);
    d.help = d.help.map(|h| relativize_build_paths(&h, out));
    d.note = d.note.map(|n| relativize_build_paths(&n, out));
    d
}

/// One pass of [`relativize_build_paths`] for one spelling of the directory,
/// written without its leading `/`.
fn replace_build_prefix(text: &str, needle: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(needle) {
        let end = at + needle.len();
        let after = &rest[end..];
        // The directory itself, not a longer name that begins with it.
        if !ends_a_name(after) {
            out.push_str(&rest[..end]);
            rest = after;
            continue;
        }
        // What leads up to it: a chain of `../` for a path relative to the
        // working directory, or one `/` for an absolute path.
        let mut start = at;
        while rest[..start].ends_with("../") {
            start -= 3;
        }
        if start == at && rest[..start].ends_with('/') {
            start -= 1;
        }
        out.push_str(&rest[..start]);
        let consumed = push_build_relative(&mut out, after);
        rest = &after[consumed..];
    }
    out.push_str(rest);
    out
}

/// Whether the text right after a match of the build directory ends its name,
/// so `glyph-check-scratch-7-1` does not match inside `glyph-check-scratch-7-10`.
fn ends_a_name(after: &str) -> bool {
    after
        .chars()
        .next()
        .is_none_or(|c| !(c.is_alphanumeric() || c == '-' || c == '_' || c == '.'))
}

/// Write what replaces the build directory in a path, given the text after
/// it, and return how much of that text it consumed: `<glyph-runtime>/` for
/// the staged runtime, nothing before a path relative to the build, and `.`
/// for the directory itself.
fn push_build_relative(out: &mut String, after: &str) -> usize {
    let runtime = "/.glyph-runtime/";
    if after.starts_with(runtime) {
        out.push_str(RUNTIME_NAME);
        out.push('/');
        runtime.len()
    } else if after.starts_with('/') {
        1
    } else {
        out.push('.');
        0
    }
}

/// The pass of [`relativize_build_paths`] over relative spellings of the build
/// directory: each relative path ending in the directory's name is resolved
/// against `cwd` (as given and canonical) and rewritten when it lands on `out`
/// (as given or canonical). `../glyph-check-scratch-16305-0/x.ts` from a
/// sibling of the temp directory and `../../T/glyph-check-scratch-16305-0/x.ts`
/// from deeper both resolve there. Absolute paths are left to
/// [`relativize_absolute_spellings`].
fn replace_relative_spellings(text: &str, out: &std::path::Path, cwd: &std::path::Path) -> String {
    let Some(name) = out.file_name().and_then(|n| n.to_str()) else {
        return text.to_string();
    };
    let mut targets = vec![normalize_lexically(out)];
    if let Ok(canon) = out.canonicalize() {
        targets.push(normalize_lexically(&canon));
    }
    let mut bases = vec![cwd.to_path_buf()];
    if let Ok(canon) = cwd.canonicalize() {
        bases.push(canon);
    }
    let mut written = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(name) {
        let end = at + name.len();
        let after = &rest[end..];
        // Where the path begins: back over the characters a path is made of.
        let start = rest[..at]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| !(c.is_whitespace() || "'\"`()<>,".contains(c)))
            .last()
            .map_or(at, |(i, _)| i);
        let token = &rest[start..end];
        let joined = start == at || rest[..at].ends_with('/') || rest[..at].ends_with('\\');
        let relative = !token.starts_with('/') && !std::path::Path::new(token).is_absolute();
        let lands = joined
            && relative
            && ends_a_name(after)
            && bases
                .iter()
                .any(|b| targets.contains(&normalize_lexically(&b.join(token))));
        if !lands {
            written.push_str(&rest[..end]);
            rest = after;
            continue;
        }
        written.push_str(&rest[..start]);
        let consumed = push_build_relative(&mut written, after);
        rest = &after[consumed..];
    }
    written.push_str(rest);
    written
}

/// `path` with `.` dropped and each `..` taken against the name before it,
/// without touching the file system. A `..` above the root stays at the root.
fn normalize_lexically(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut parts: Vec<Component> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(parts.last(), Some(Component::Normal(_))) {
                    parts.pop();
                } else if parts.is_empty() {
                    parts.push(c);
                }
            }
            _ => parts.push(c),
        }
    }
    parts.iter().collect()
}

/// Rewrite `tsc`'s output, mapping each error whose file is one of our generated
/// modules back onto its Glyph source. Lines that don't parse as a located error
/// or don't belong to a known module are kept as-is.
pub fn remap_tsc_output(raw: &str, maps: &[ModuleMap], with_color: bool) -> String {
    let mut out = String::new();
    for line in raw.lines() {
        match parse_tsc_line(line) {
            Some(err) => match find_module(maps, err.path)
                .and_then(|m| m.span_for(err.line, err.col).map(|at| (m, at)))
            {
                Some((m, at)) => {
                    out.push_str(&render_tsc_error(
                        &m.glyph_path,
                        &m.glyph_source,
                        at.span,
                        at.exact,
                        err.code,
                        err.message,
                        is_narrowing_note(err.code, &m.glyph_source, at.statement),
                        with_color,
                    ));
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                None => {
                    out.push_str(line);
                    out.push('\n');
                }
            },
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// Like [`remap_tsc_output`], but produces structured diagnostics for `--json`.
/// A mappable error is rendered against its Glyph source (with a remapped span);
/// an unmappable one keeps its `.ts` location so nothing is dropped. `raw` is the
/// output of a `tsc` that failed, so the result is never empty.
pub fn remap_tsc_to_diagnostics(raw: &str, maps: &[ModuleMap]) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    // A remapped error lands on a Glyph span, so the declaration containing it
    // is the same relation every other stage reports; the module's own source
    // is right here, so it is a parse away rather than unknowable. Parse each
    // module at most once, and only when an error actually lands in it.
    let mut parsed: IndexMap<usize, Option<glyph_ast::Module>> = IndexMap::new();
    for line in raw.lines() {
        let Some(err) = parse_tsc_line(line) else {
            continue;
        };
        match find_module_index(maps, err.path)
            .and_then(|i| maps[i].span_for(err.line, err.col).map(|s| (i, s)))
        {
            Some((i, at)) => {
                let span = at.span;
                let m = &maps[i];
                let entity = parsed
                    .entry(i)
                    .or_insert_with(|| glyph_parser::parse(&m.glyph_source).ok())
                    .as_ref()
                    .and_then(|module| {
                        crate::diagnostic::entity_id(&m.glyph_path, module, span.start)
                    });
                out.push(Diagnostic::new(
                    &m.glyph_path,
                    &m.glyph_source,
                    span,
                    err.code,
                    "error",
                    "tsc",
                    err.message.to_string(),
                    // The help the terminal prints under the same error, so
                    // the JSON is not the poorer of the two (G299).
                    Some(crate::render::tsc_help(at.exact)),
                    is_narrowing_note(err.code, &m.glyph_source, at.statement),
                    entity,
                ))
            }
            None => {
                out.push(unmapped(err.code, err.path, err.line, err.col, err.message))
            }
        }
    }
    // A failure with no line of that shape is still a failure, and a caller
    // counting errors must not read it as a pass: `tsc` refused its config or
    // its command line, or died before it reported anything.
    if out.is_empty() {
        let raw = raw.trim();
        let (code, message) = raw
            .strip_prefix("error ")
            .and_then(|rest| rest.split_once(": "))
            .filter(|(code, _)| code.starts_with("TS") && !code.contains(' '))
            .unwrap_or(("tsc", raw));
        let message = if message.is_empty() {
            "tsc failed and printed nothing"
        } else {
            message
        };
        out.push(unmapped(code, "tsconfig.json", 1, 1, message));
    }
    out
}

/// A `tsc` error that was never mapped onto Glyph source, at the place `tsc`
/// itself names.
fn unmapped(code: &str, path: &str, line: usize, col: usize, message: &str) -> Diagnostic {
    // No `entity`: this error was never mapped onto Glyph source,
    // so there is no span for a declaration to contain.
    let at = Pos {
        line: line as u32,
        col: col as u32,
        offset: 0,
    };
    Diagnostic {
        code: code.to_string(),
        severity: "error".to_string(),
        message: message.to_string(),
        file: path.to_string(),
        range: Range {
            start: at.clone(),
            end: at,
        },
        stage: "tsc".to_string(),
        entity: None,
        // No union either: a `tsc` error that was never mapped
        // onto Glyph source is not about a Glyph declaration.
        union: None,
        missing_variants: None,
        missing_fields: None,
        help: None,
        note: None,
        // Nor any of the structured facts. This diagnostic is
        // about a `.ts` file the emitter wrote, in TypeScript's
        // own vocabulary: there is no Glyph module to name, no
        // Glyph declaration to blame, and `TS2339` has no section
        // in Glyph's catalogue to point at.
        module: None,
        expected: None,
        actual: None,
        cause: None,
        alternatives: None,
        alternatives_kind: None,
        related: None,
        explain: None,
        next: None,
        next_subject: None,
        subject: None,
        insert_before: None,
        insert_replaces_from: None,
        repair: None,
        literal_keys: None,
    }
}

struct TscError<'a> {
    path: &'a str,
    line: usize,
    col: usize,
    code: &'a str,
    message: &'a str,
}

/// Parse one `tsc` diagnostic line: `path(line,col): error TSxxxx: message`.
fn parse_tsc_line(line: &str) -> Option<TscError<'_>> {
    let err_at = line.find("): error TS")?;
    let before = &line[..err_at]; // `path(line,col`
    let open = before.rfind('(')?;
    let path = &before[..open];
    let (l, c) = before[open + 1..].split_once(',')?;
    let line_no: usize = l.trim().parse().ok()?;
    let col_no: usize = c.trim().parse().ok()?;

    // After `): error `: `TSxxxx: message`.
    let rest = &line[err_at + "): error ".len()..];
    let (code, message) = rest.split_once(':')?;
    Some(TscError {
        path,
        line: line_no,
        col: col_no,
        code: code.trim(),
        message: message.trim(),
    })
}

/// Find the module whose emitted `.ts` matches `tsc`'s reported path. `tsc`
/// prints a path relative to its own cwd (or an absolute one); we match on the
/// trailing segments being our `ts_rel` at a path boundary.
///
/// The **longest** match wins, not the first (G107). A tree build folds every
/// project's maps into one list, keyed by where each file landed in the out
/// tree, so a nested project's `dist/beta/main.ts` and the root project's
/// `dist/main.ts` are distinct keys. Were a bare `main.ts` ever to reach this
/// list, first-wins would let it claim `dist/beta/main.ts` and quote a
/// diagnostic against a file that has nothing to do with it. A more qualified
/// key is a more specific claim on the path, so it outranks a shorter one;
/// among equally long matches the first still wins, keeping the result stable.
fn find_module<'a>(maps: &'a [ModuleMap], tsc_path: &str) -> Option<&'a ModuleMap> {
    find_module_index(maps, tsc_path).map(|i| &maps[i])
}

/// The same match as [`find_module`], by index, for the caller that also needs
/// to key a per-module cache off it.
fn find_module_index(maps: &[ModuleMap], tsc_path: &str) -> Option<usize> {
    let norm = tsc_path.replace('\\', "/");
    let mut best: Option<usize> = None;
    for (i, m) in maps.iter().enumerate() {
        if norm != m.ts_rel && !norm.ends_with(&format!("/{}", m.ts_rel)) {
            continue;
        }
        if best.is_none_or(|b| m.ts_rel.len() > maps[b].ts_rel.len()) {
            best = Some(i);
        }
    }
    best
}

/// Byte offset of a 1-based `(line, col)` in `src`. `col` counts characters
/// (as `tsc` reports); the returned offset is in bytes so it can be compared
/// against the byte-keyed source map.
fn line_col_to_byte(src: &str, line: usize, col: usize) -> usize {
    let mut offset = 0usize;
    for (i, l) in src.split_inclusive('\n').enumerate() {
        if i + 1 == line {
            let col_off = l
                .char_indices()
                .nth(col.saturating_sub(1))
                .map(|(b, _)| b)
                .unwrap_or(l.len());
            return offset + col_off;
        }
        offset += l.len();
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u32, end: u32) -> Span {
        Span::new(start, end)
    }

    fn range(start: usize, end: usize, span: Span, kind: MappedKind) -> MappedRange {
        MappedRange {
            start,
            end,
            span,
            kind,
        }
    }

    fn stmt(start: usize, end: usize, span: Span) -> MappedRange {
        range(start, end, span, MappedKind::Stmt)
    }

    /// G285. A position inside an argument maps to the argument, not to the
    /// statement holding the call, and says so in its help. A position in code
    /// the emitter wrote around the expressions maps to the statement, and the
    /// help says that instead.
    #[test]
    fn a_position_maps_to_the_innermost_range_containing_it() {
        let ts = "let full = join(\"a\", 42);\n";
        let glyph = "  let full = join(\n    \"a\",\n    42,\n  )\n";
        let stmt_span = span(2, glyph.len() as u32 - 1);
        let call_span = span(13, glyph.len() as u32 - 1);
        let arg_start = glyph.find("42").unwrap() as u32;
        let arg_span = span(arg_start, arg_start + 2);
        let a_start = glyph.find("\"a\"").unwrap() as u32;
        let a_span = span(a_start, a_start + 3);
        let m = ModuleMap {
            ts_rel: "main.ts".to_string(),
            glyph_path: "main".to_string(),
            glyph_source: glyph.to_string(),
            ts_source: ts.to_string(),
            source_map: vec![
                stmt(0, ts.len(), stmt_span),
                range(11, 24, call_span, MappedKind::Expr),
                range(16, 19, a_span, MappedKind::Expr),
                range(21, 23, arg_span, MappedKind::Expr),
            ],
        };
        // `42` is at ts column 22 (1-based).
        let at = m.span_for(1, 22).expect("mapped");
        assert_eq!(at.span, arg_span, "the argument, not the `let`");
        assert!(at.exact);
        assert_eq!(at.statement, stmt_span);
        // The `;` after the call is the statement's own code.
        let at = m.span_for(1, 25).expect("mapped");
        assert_eq!(at.span, stmt_span);
        assert!(!at.exact);

        let raw = "out/main.ts(1,22): error TS2345: Argument of type 'number' is not assignable to parameter of type 'string'.\n";
        let out = remap_tsc_output(raw, std::slice::from_ref(&m), false);
        assert!(out.contains("main:3:5"), "the caret is on `42`: {out}");
        assert!(out.contains(crate::render::TSC_HELP_EXACT), "{out}");
        assert!(!out.contains("generated `.ts`"), "no pointer at the .ts: {out}");
        let raw = "out/main.ts(1,25): error TS1005: ';' expected.\n";
        let out = remap_tsc_output(raw, std::slice::from_ref(&m), false);
        assert!(out.contains("main:1:3"), "the statement: {out}");
        assert!(out.contains(crate::render::TSC_HELP_STATEMENT), "{out}");
    }

    /// G299. The `--json` diagnostic for a mapped `tsc` error carries the help
    /// line the terminal prints for the same error, on both kinds of position,
    /// so an agent reading the JSON is told what a person reading the terminal
    /// is told.
    #[test]
    fn the_json_help_is_the_terminal_help() {
        let ts = "let full = join(\"a\", 42);\n";
        let glyph = "  let full = join(\n    \"a\",\n    42,\n  )\n";
        let stmt_span = span(2, glyph.len() as u32 - 1);
        let arg_start = glyph.find("42").unwrap() as u32;
        let arg_span = span(arg_start, arg_start + 2);
        let m = ModuleMap {
            ts_rel: "main.ts".to_string(),
            glyph_path: "main".to_string(),
            glyph_source: glyph.to_string(),
            ts_source: ts.to_string(),
            source_map: vec![
                stmt(0, ts.len(), stmt_span),
                range(21, 23, arg_span, MappedKind::Expr),
            ],
        };
        for (raw, expected) in [
            (
                "out/main.ts(1,22): error TS2345: Argument of type 'number' is not assignable to parameter of type 'string'.\n",
                crate::render::TSC_HELP_EXACT,
            ),
            (
                "out/main.ts(1,25): error TS1005: ';' expected.\n",
                crate::render::TSC_HELP_STATEMENT,
            ),
        ] {
            let terminal = remap_tsc_output(raw, std::slice::from_ref(&m), false);
            let json = remap_tsc_to_diagnostics(raw, std::slice::from_ref(&m));
            assert_eq!(json.len(), 1, "{json:?}");
            let help = json[0].help.as_deref().expect("the JSON carries a help");
            assert_eq!(help, expected);
            assert!(terminal.contains(help), "the terminal prints the same help: {terminal}");
        }
        // An error that maps onto no Glyph source is printed raw in the
        // terminal, with no help, and the JSON says the same.
        let raw = "out/other.ts(1,1): error TS2304: Cannot find name 'x'.\n";
        let json = remap_tsc_to_diagnostics(raw, std::slice::from_ref(&m));
        assert_eq!(json[0].help, None);
        // A failure with no position in it is an error too, never an empty list
        // a caller would count as a pass.
        for (raw, code, message) in [
            ("error TS5023: Unknown compiler option 'x'.\n", "TS5023", "Unknown compiler option 'x'."),
            ("FATAL ERROR: JavaScript heap out of memory\n", "tsc", "FATAL ERROR: JavaScript heap out of memory"),
            ("", "tsc", "tsc failed and printed nothing"),
        ] {
            let json = remap_tsc_to_diagnostics(raw, std::slice::from_ref(&m));
            assert_eq!(json.len(), 1, "{raw:?}");
            assert_eq!((json[0].code.as_str(), json[0].severity.as_str()), (code, "error"));
            assert_eq!(json[0].message, message);
        }
    }

    #[test]
    fn is_narrowing_note_fires_only_where_it_explains_something() {
        // G98. The note attaches to a TS2322 whose Glyph span holds a `match`
        // with an `is` arm, which is the shape whose message says nothing about
        // why. It is a note and not a check precisely because the shape has a
        // legitimate counterexample; a note on a failure that already happened
        // cannot fire on correct code.
        let with_is = "pub fn pick(r: Row) -> Option<string> {\n  return match r.v {\n    is string => Some(r.v),\n    else => None,\n  }\n}\n";
        assert!(
            is_narrowing_note("TS2322", with_is, span(0, with_is.len() as u32)).is_some(),
            "fires on a match with an `is` arm"
        );
        // A different tsc error over the same source is not about narrowing.
        assert!(
            is_narrowing_note("TS2339", with_is, span(0, with_is.len() as u32)).is_none(),
            "only TS2322"
        );
        // A TS2322 with no `is` arm in range gets no note.
        let no_is = "pub fn f() -> string {\n  return match n {\n    0 => \"a\",\n    else => \"b\",\n  }\n}\n";
        assert!(
            is_narrowing_note("TS2322", no_is, span(0, no_is.len() as u32)).is_none(),
            "no `is` arm, no note"
        );
    }

    #[test]
    fn a_scratch_path_is_written_under_the_runtime_name_or_relative_to_the_build() {
        let out = std::path::Path::new("/var/folders/xy/T/glyph-check-scratch-86340-0");
        let raw = "../../../../var/folders/xy/T/glyph-check-scratch-86340-0/.glyph-runtime/internal/react.ts(33,26): \
                   error TS2307: Cannot find module 'react/jsx-runtime'.\n\
                   ../../var/folders/xy/T/glyph-check-scratch-86340-0/lib/main.ts(9,24): error TS2307: Cannot find module 'react'.\n\
                   src/main.ts(3,1): error TS1192: Module '\"/var/folders/xy/T/glyph-check-scratch-86340-0/ui\"' has no default export.\n";
        let got = relativize_build_paths(raw, out);
        assert_eq!(
            got,
            "<glyph-runtime>/internal/react.ts(33,26): error TS2307: Cannot find module 'react/jsx-runtime'.\n\
             lib/main.ts(9,24): error TS2307: Cannot find module 'react'.\n\
             src/main.ts(3,1): error TS1192: Module '\"ui\"' has no default export.\n"
        );
        assert!(!got.contains("glyph-check-scratch"), "{got}");
    }

    #[test]
    fn a_parent_relative_path_into_the_build_is_resolved_against_the_working_directory() {
        // The CI shape: `tsc` runs in a project that sits beside the scratch
        // directory and names a file there from the shared parent.
        let out = std::path::Path::new("/tmp/glyph-check-scratch-16305-0");
        let cwd = std::path::Path::new("/tmp/glyph_determinism_1_2_3");
        let raw = "../glyph-check-scratch-16305-0/.glyph-runtime/internal/react.ts(33,26): \
                   error TS2307: Cannot find module 'react/jsx-runtime'.\n\
                   ../glyph-check-scratch-16305-0/main.ts(1,1): error TS1192: Module '\"../glyph-check-scratch-16305-0/ui\"' has no default export.\n";
        let got = relativize_build_paths_from(raw, out, cwd);
        assert_eq!(
            got,
            "<glyph-runtime>/internal/react.ts(33,26): error TS2307: Cannot find module 'react/jsx-runtime'.\n\
             main.ts(1,1): error TS1192: Module '\"ui\"' has no default export.\n"
        );

        // From deeper, through `./`, and from the parent itself.
        let deep = std::path::Path::new("/tmp/a/b");
        let raw = "../../glyph-check-scratch-16305-0/.glyph-runtime/internal/react.ts(1,1): error TS1: a\n\
                   ./../../x/../glyph-check-scratch-16305-0/lib/m.ts(1,1): error TS2: b\n";
        assert_eq!(
            relativize_build_paths_from(raw, out, deep),
            "<glyph-runtime>/internal/react.ts(1,1): error TS1: a\n\
             lib/m.ts(1,1): error TS2: b\n"
        );
        let raw = "glyph-check-scratch-16305-0/m.ts(1,1): error TS3: c\n";
        assert_eq!(
            relativize_build_paths_from(raw, out, std::path::Path::new("/tmp")),
            "m.ts(1,1): error TS3: c\n"
        );
    }

    #[test]
    fn a_relative_path_that_lands_outside_the_build_is_left_alone() {
        let out = std::path::Path::new("/tmp/glyph-check-scratch-16305-0");
        let cwd = std::path::Path::new("/tmp/a/b");
        // One `..` short, a different parent, and a longer name.
        let raw = "../glyph-check-scratch-16305-0/m.ts(1,1): error TS1: a\n\
                   ../../other/glyph-check-scratch-16305-0/m.ts(1,1): error TS2: b\n\
                   ../../glyph-check-scratch-16305-01/m.ts(1,1): error TS3: c\n";
        assert_eq!(relativize_build_paths_from(raw, out, cwd), raw);
    }

    #[test]
    fn a_path_outside_the_build_or_a_longer_name_is_left_alone() {
        let out = std::path::Path::new("/tmp/glyph-check-scratch-7-1");
        let raw = "/tmp/glyph-check-scratch-7-10/x.ts(1,1): error TS1: a\n\
                   ../node_modules/react/index.d.ts(1,1): error TS2: b\n\
                   /tmp/glyph-check-scratch-7-1(1,1): error TS3: c\n";
        let got = relativize_build_paths(raw, out);
        assert_eq!(
            got,
            "/tmp/glyph-check-scratch-7-10/x.ts(1,1): error TS1: a\n\
             ../node_modules/react/index.d.ts(1,1): error TS2: b\n\
             .(1,1): error TS3: c\n"
        );
    }

    #[test]
    fn a_module_path_maps_onto_its_glyph_source_before_it_is_relativized() {
        let glyph = "module main\nfn bad() -> string { return 2 }\n";
        let ts = "export function bad(): string {\n  return 2;\n}\n";
        let ret = ts.find("return 2").unwrap();
        let start = glyph.find("return 2").unwrap() as u32;
        let maps = vec![ModuleMap {
            ts_rel: "glyph-check-scratch-1-0/main.ts".into(),
            glyph_path: "main".into(),
            glyph_source: glyph.into(),
            ts_source: ts.into(),
            source_map: vec![stmt(ret, ret + 9, span(start, start + 8))],
        }];
        let out = std::path::Path::new("/var/folders/xy/T/glyph-check-scratch-1-0");
        let raw = "../../var/folders/xy/T/glyph-check-scratch-1-0/main.ts(2,3): error TS2322: Type 'number' is not assignable to type 'string'.\n";
        let diags: Vec<Diagnostic> = remap_tsc_to_diagnostics(raw, &maps)
            .into_iter()
            .map(|d| relativize_diagnostic(d, out))
            .collect();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].file, "main.glyph");
    }

    #[test]
    fn parses_a_tsc_error_line() {
        let e =
            parse_tsc_line("out/main.ts(59,26): error TS2339: Property 'value' does not exist.")
                .expect("parsed");
        assert_eq!(e.path, "out/main.ts");
        assert_eq!((e.line, e.col), (59, 26));
        assert_eq!(e.code, "TS2339");
        assert_eq!(e.message, "Property 'value' does not exist.");
    }

    #[test]
    fn remaps_onto_glyph_source() {
        // Two Glyph "declarations": the error's .ts offset falls in the second.
        let glyph = "module main\nfn a() -> number { return 1 }\nfn bad() -> string { return 2 }\n";
        let ts = "line0\nline1\nline2 with the error here\n";
        // Checkpoint at offset 0 -> span of `a`; at offset 12 -> span of `bad`.
        let a_span = span(12, 41);
        let bad_span = span(42, 73);
        let m = ModuleMap {
            ts_rel: "main.ts".to_string(),
            glyph_path: "main.glyph".to_string(),
            glyph_source: glyph.to_string(),
            ts_source: ts.to_string(),
            source_map: vec![stmt(0, 12, a_span), stmt(12, ts.len(), bad_span)],
        };
        // The error is on ts line 3 (offset 12..), so it maps to `bad_span`.
        let raw =
            "out/main.ts(3,7): error TS2322: Type 'number' is not assignable to type 'string'.\n";
        let out = remap_tsc_output(raw, std::slice::from_ref(&m), false);
        assert!(out.contains("main.glyph"), "renders against glyph: {out}");
        assert!(out.contains("TS2322"), "keeps the tsc code: {out}");
        assert!(
            !out.contains("main.ts(3,7)"),
            "the raw .ts location is gone: {out}"
        );
    }

    #[test]
    fn the_most_qualified_module_claims_the_path() {
        // G107, the matcher's half. A tree build folds every project's maps
        // into one list; `build.rs` keys them by where each file landed, but
        // the matcher must not depend on that keying being perfect. A bare
        // `main.ts` sitting first must never claim `dist/beta/main.ts` away
        // from the entry that names the whole path.
        let module = |ts_rel: &str, glyph_path: &str| ModuleMap {
            ts_rel: ts_rel.to_string(),
            glyph_path: glyph_path.to_string(),
            glyph_source: "module main\n".to_string(),
            ts_source: "x\n".to_string(),
            source_map: vec![stmt(0, 2, span(0, 11))],
        };
        let maps = vec![
            module("main.ts", "root/main"),
            module("beta/main.ts", "beta/main"),
        ];
        assert_eq!(
            find_module(&maps, "dist/beta/main.ts").map(|m| m.glyph_path.as_str()),
            Some("beta/main"),
            "the longer key wins over a bare one that also matches"
        );
        // The shorter key still owns the path that only it matches.
        assert_eq!(
            find_module(&maps, "dist/main.ts").map(|m| m.glyph_path.as_str()),
            Some("root/main"),
        );
        // Order must not decide it either way.
        let flipped = vec![
            module("beta/main.ts", "beta/main"),
            module("main.ts", "root/main"),
        ];
        assert_eq!(
            find_module(&flipped, "dist/beta/main.ts").map(|m| m.glyph_path.as_str()),
            Some("beta/main"),
        );
        assert!(find_module(&maps, "dist/gamma/other.ts").is_none());
    }

    #[test]
    fn passes_through_unknown_files_and_summaries() {
        let m = ModuleMap {
            ts_rel: "main.ts".to_string(),
            glyph_path: "main.glyph".to_string(),
            glyph_source: "module main\n".to_string(),
            ts_source: "x\n".to_string(),
            source_map: vec![stmt(0, 2, span(0, 11))],
        };
        let raw = "std/http.ts(4,2): error TS1005: ';' expected.\nFound 1 error.\n";
        let out = remap_tsc_output(raw, std::slice::from_ref(&m), false);
        assert!(
            out.contains("std/http.ts(4,2)"),
            "stdlib error passes through: {out}"
        );
        assert!(
            out.contains("Found 1 error."),
            "summary passes through: {out}"
        );
    }

    /// G181, the `tsc` half. A remapped `tsc` error already carries a Glyph
    /// span (the source-map checkpoint it was rendered against), and the
    /// module's own source is right here in `ModuleMap`, so the enclosing
    /// declaration is a parse away rather than unknowable. An unmappable
    /// error still names nothing, because for that one there is no Glyph
    /// span to be inside of.
    #[test]
    fn remapped_tsc_diagnostics_name_the_enclosing_declaration() {
        let glyph =
            "module main\n\nfn a() -> number {\n  return 1\n}\n\nfn bad() -> string {\n  return 2\n}\n";
        let a_start = glyph.find("fn a").unwrap() as u32;
        let bad_start = glyph.find("fn bad").unwrap() as u32;
        let ts = "line0\nline1\nline2 with the error here\n";
        let m = ModuleMap {
            ts_rel: "main.ts".to_string(),
            // `build.rs` puts the module path here, which is the spelling
            // `from_type_error` qualifies an entity with.
            glyph_path: "main".to_string(),
            glyph_source: glyph.to_string(),
            ts_source: ts.to_string(),
            source_map: vec![
                stmt(0, 12, span(a_start, bad_start - 1)),
                stmt(12, ts.len(), span(bad_start, glyph.len() as u32)),
            ],
        };
        // ts line 3 starts at offset 12, so the error maps to `bad`.
        let raw = "out/main.ts(3,7): error TS2322: Type 'number' is not assignable to type 'string'.\n\
            std/http.ts(4,2): error TS1005: ';' expected.\n";
        let diags = remap_tsc_to_diagnostics(raw, std::slice::from_ref(&m));
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert_eq!(
            diags[0].entity.as_deref(),
            Some("main::bad"),
            "the remapped error names the declaration its span sits in"
        );
        assert_eq!(
            diags[1].entity, None,
            "an unmappable error has no Glyph span, so it names nothing"
        );
    }
}
