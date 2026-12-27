//! ariadne-rendered diagnostic strings.
//!
//! The day-11 cut printed one-line strings like
//! `app.glyph: import: \`bogus\` is not exported by \`lib\``. Day 13
//! replaces those with multi-line ariadne reports that show the source
//! line, a caret pointer, and the error message in context — an
//! incremental step toward Phase 1 week 7's full "Elm quality" audit.
//!
//! Color output is enabled by default; tests pass `false` via the
//! `with_color` parameter to produce stable, ANSI-free snapshots.

use ariadne::{Color, Config, IndexType, Label, Report, ReportKind, Source};

use glyph_ast::Span;
use glyph_emit::EmitError;
use glyph_parser::ParseError;
use glyph_resolver::ResolveError;
use glyph_typechecker::{Severity, TypeError};

/// Render a `ParseError` as an ariadne report. `path` is the
/// source-id used by ariadne's cache; `source` is the file's text.
/// Returns the rendered diagnostic as a String (multi-line, with or
/// without ANSI color depending on `with_color`).
pub fn render_parse_error(
    path: &str,
    source: &str,
    err: &ParseError,
    with_color: bool,
) -> String {
    let span = err.span();
    let message = format!("{err}");
    build_report(
        path,
        source,
        span,
        "parse",
        &message,
        err.code(),
        err.help().as_deref(),
        None,
        with_color,
        Severity::Error,
    )
}

/// Render an `E0500` format refusal (D14) as an ariadne warning under the
/// `format` stage tag: the comment's span, what holds it, and the fix as help.
pub fn render_format_refusal(
    path: &str,
    source: &str,
    refusal: &glyph_formatter::Refusal,
    with_color: bool,
) -> String {
    build_report(
        path,
        source,
        refusal.span,
        "format",
        &refusal.problem,
        "E0500",
        Some(&refusal.fix),
        None,
        with_color,
        Severity::Warning,
    )
}

/// Render an `E0405` (G885), a test annotation inside a `///` comment, as an
/// ariadne warning under the `lint` stage tag.
pub fn render_commented_test(
    path: &str,
    source: &str,
    test: &glyph_lsp::diagnostic::CommentedTest,
    with_color: bool,
) -> String {
    let (message, help) = glyph_lsp::diagnostic::commented_test_text(test);
    build_report(
        path,
        source,
        test.span,
        "lint",
        &message,
        "E0405",
        Some(&help),
        None,
        with_color,
        Severity::Warning,
    )
}

/// Render a `ResolveError` (covers DuplicateName, RelativeImport,
/// UnresolvedName, UnresolvedModule, UnknownExportedName) as an ariadne
/// report. `next` is the structured diagnostic's `next` query as a line
/// (`NextQuery::line`), printed in the note.
pub fn render_resolve_error(
    path: &str,
    source: &str,
    err: &ResolveError,
    next: Option<&str>,
    with_color: bool,
) -> String {
    let span = err.span();
    let message = format!("{err}");
    let stage = stage_label_for(err);
    let severity = match err.severity() {
        glyph_resolver::Severity::Warning => Severity::Warning,
        glyph_resolver::Severity::Error => Severity::Error,
    };
    build_report_labeled(
        path,
        source,
        span,
        stage,
        &message,
        err.code(),
        err.help().as_deref(),
        None,
        next,
        with_color,
        severity,
        None,
    )
}

/// Render a malformed `glyph` key (`E0116`, D74) against the manifest text,
/// under the `config` stage tag. `path` names the manifest.
pub fn render_config_error(
    path: &str,
    source: &str,
    err: &glyph_resolver::ConfigError,
    with_color: bool,
) -> String {
    build_report(
        path,
        source,
        err.span,
        "config",
        &err.message,
        err.code(),
        err.help.as_deref(),
        None,
        with_color,
        Severity::Error,
    )
}

/// Render a `TypeError` as an ariadne report under the `typecheck` stage
/// tag. `next` is the structured diagnostic's `next` query as a line, printed
/// in the note.
pub fn render_type_error(
    path: &str,
    source: &str,
    err: &TypeError,
    next: Option<&str>,
    with_color: bool,
) -> String {
    let span = err.span();
    let message = format!("{err}");
    build_report_labeled(
        path,
        source,
        span,
        "typecheck",
        &message,
        err.code(),
        err.help().as_deref(),
        err.note_in(source).as_deref(),
        next,
        with_color,
        err.severity(),
        err.labels(),
    )
}

/// Render an `EmitError` (a construct whose TS emission isn't implemented
/// yet) as an ariadne report under the `emit` stage tag.
pub fn render_emit_error(
    path: &str,
    source: &str,
    err: &EmitError,
    with_color: bool,
) -> String {
    let span = err.span();
    let message = format!("{err}");
    build_report(
        path,
        source,
        span,
        "emit",
        &message,
        err.code(),
        err.help().as_deref(),
        err.note(),
        with_color,
        Severity::Error,
    )
}

/// Render a diagnostic already in structured form at `span` of `source`. The
/// example gate uses it to print a diagnostic of the copy it compiled against
/// the file the author wrote, at the position it was carried back to (G808).
pub fn render_structured(
    path: &str,
    source: &str,
    span: (u32, u32),
    d: &crate::diagnostic::Diagnostic,
    with_color: bool,
) -> String {
    let severity = match d.severity.as_str() {
        "warning" => Severity::Warning,
        _ => Severity::Error,
    };
    build_report(
        path,
        source,
        Span::new(span.0, span.1),
        &d.stage,
        &d.message,
        &d.code,
        d.help.as_deref(),
        d.note.as_deref(),
        with_color,
        severity,
    )
}

/// The help on a `tsc` error whose position landed inside one of the author's
/// expressions: the caret is already on the piece `tsc` rejected (G285).
pub const TSC_HELP_EXACT: &str = "TypeScript's checker rejected the code this expression compiles to. The caret is on the Glyph expression that produced it.";

/// The help on a `tsc` error whose position fell in code the compiler wrote
/// around the author's expressions (a hoisted temporary, the `switch` a
/// `match` lowers to), so the caret covers the statement that code came from.
pub const TSC_HELP_STATEMENT: &str = "TypeScript's checker rejected code the compiler generated for this statement, so the caret covers the whole statement. The position inside it is in the generated `.ts` in the build output.";

/// The help a mapped `tsc` error carries, by whether its position landed inside
/// one of the author's expressions. One function, read by the terminal render
/// and by the `--json` diagnostic, so the two surfaces cannot tell a person and
/// an agent different things about one error (G299).
pub fn tsc_help(exact: bool) -> &'static str {
    if exact {
        TSC_HELP_EXACT
    } else {
        TSC_HELP_STATEMENT
    }
}

/// Render an external (`tsc`) diagnostic remapped onto Glyph source: `span` is
/// the originating Glyph span, `exact` whether it is the expression `tsc`
/// pointed into (otherwise the enclosing statement), `code` the `tsc` code
/// (`TS2339`), `message` the text after it. Shown under a `tsc` stage tag so
/// the reader knows it came from the TypeScript back-end.
#[allow(clippy::too_many_arguments)]
pub fn render_tsc_error(
    path: &str,
    source: &str,
    span: Span,
    exact: bool,
    code: &str,
    message: &str,
    note: Option<&str>,
    with_color: bool,
) -> String {
    build_report(
        path,
        source,
        span,
        "tsc",
        message,
        code,
        Some(tsc_help(exact)),
        note,
        with_color,
        Severity::Error,
    )
}

/// The stage tag a `ResolveError` is reported under, re-exported from the one
/// table that decides it (`glyph_lsp::diagnostic`). The renderer puts it on the
/// label and the `--json` shape puts it in `stage`; a diagnostic that said
/// `resolve` in the terminal and `collect` in the JSON would be two answers
/// about one error.
pub use glyph_lsp::diagnostic::stage_label_for;

/// Build and render an ariadne report for one diagnostic, including its stable
/// code (`[E0200]` in the header), an actionable `help` line, and an optional
/// background `note`.
#[allow(clippy::too_many_arguments)]
fn build_report(
    path: &str,
    source: &str,
    span: Span,
    stage: &str,
    message: &str,
    code: &str,
    help: Option<&str>,
    note: Option<&str>,
    with_color: bool,
    severity: Severity,
) -> String {
    build_report_labeled(
        path, source, span, stage, message, code, help, note, None, with_color, severity, None,
    )
}

/// `build_report`, for a diagnostic that points at two places (E0263, D94)
/// or names a next query: `labels` is its own label, which replaces the
/// message under the caret, and a second span with the label drawn there;
/// `next` is a `next:` line printed in the note, after the background note
/// and before the docs pointer.
///
/// The query goes in the note rather than in a second help, so a diagnostic
/// keeps one `Help:` line (the fix) and the note keeps the pointers: where
/// the other affected sites are listed, then where the code is explained.
#[allow(clippy::too_many_arguments)]
fn build_report_labeled(
    path: &str,
    source: &str,
    span: Span,
    stage: &str,
    message: &str,
    code: &str,
    help: Option<&str>,
    note: Option<&str>,
    next: Option<&str>,
    with_color: bool,
    severity: Severity,
    labels: Option<(&str, Span, &str)>,
) -> String {
    // A warning is surfaced but does not fail the build; render it yellow under
    // `ReportKind::Warning`, an error red under `ReportKind::Error`.
    let (report_kind, label_color) = match severity {
        Severity::Warning => (ReportKind::Warning, Color::Yellow),
        Severity::Error => (ReportKind::Error, Color::Red),
    };
    let path_owned = path.to_string();
    let raw_range = span.start as usize..span.end as usize;
    // Defensive clamp: a malformed span shouldn't crash ariadne. This
    // mirrors `canonical_bytes`'s tolerance in glyph-db — production
    // code prefers a usable-if-imperfect diagnostic over a panic.
    let range = clamp_range(raw_range, source);
    // The report's primary span is the *clamped* one. Passing the raw span
    // (whose start could be past-end) would render the location header as
    // `path:?:?` even though the clamp salvaged the label range.
    let primary = labels.map_or(message, |(own, _, _)| own);
    let mut label = Label::new((path_owned.clone(), range.clone()))
        .with_message(primary.to_string());
    if with_color {
        // Per-label color overrides the Config setting, so we ONLY set
        // it when the caller wants color. Tests pass `with_color: false`
        // to get a stable byte-stable snapshot.
        label = label.with_color(label_color);
    }

    // **IndexType::Byte**: Glyph's `Span` carries byte offsets (the
    // lexer advances by byte). ariadne's default `IndexType::Char` would
    // mis-align the caret on any source containing multi-byte UTF-8 —
    // and silently drop the label entirely when the byte-offset exceeds
    // the file's char count. Switching to byte indexing makes the
    // caret correct for arbitrary Glyph source.
    let config = Config::default()
        .with_color(with_color)
        .with_index_type(IndexType::Byte);
    // ariadne 0.6 takes the primary span itself rather than an id plus an
    // offset, so the span is built the same way the label's is.
    let mut builder = Report::build(report_kind, (path_owned.clone(), range.clone()))
        .with_code(code)
        .with_message(format!("{stage}: {message}"))
        .with_label(label)
        .with_config(config);
    if let Some((_, second, text)) = labels {
        let range = clamp_range(second.start as usize..second.end as usize, source);
        let mut other = Label::new((path_owned.clone(), range)).with_message(text.to_string());
        if with_color {
            other = other.with_color(Color::Blue);
        }
        builder = builder.with_label(other);
    }
    if let Some(help) = help {
        builder = builder.with_help(help);
    }
    // Link the diagnostic to its documentation. A Glyph `E`-code has a section in
    // the error-codes reference (anchored by the lowercased code) and a
    // `glyph --explain` entry; append that as a note so the fix is one click or
    // one command away. tsc-passthrough codes (`TS…`) have no Glyph doc section.
    //
    // Built from the same `explain_pointer` the `--json` shape carries in its
    // `explain` field, so the terminal and the JSON cannot send a reader to two
    // different places (G220).
    let doc_note = glyph_lsp::diagnostic::explain_pointer(code)
        .map(|p| format!("docs: {} (or run `{}`)", p.docs, p.command));
    let lines: Vec<&str> = [note, next, doc_note.as_deref()].into_iter().flatten().collect();
    if !lines.is_empty() {
        builder = builder.with_note(lines.join("\n"));
    }
    let report = builder.finish();

    let mut buf: Vec<u8> = Vec::new();
    // The cache's source-id type must match the Report's S::SourceId,
    // which the builder infers from the `path_owned` argument (a String).
    // ariadne's Cache impl for `(Id, Source<I>)` requires `Id` to match
    // exactly, so we use String here too.
    let cache = (path_owned.clone(), Source::from(source));
    // `write` returns io::Result; the underlying writer is a Vec<u8>
    // which can't fail at the IO layer.
    let _ = report.write(cache, &mut buf);
    String::from_utf8(buf).unwrap_or_else(|_| {
        // ariadne sometimes emits non-UTF8 sequences when terminal
        // detection produces unexpected escapes. With `with_color(false)`
        // the output is plain UTF-8, so this branch should never fire
        // in tests; in production, fall back to the message-only string.
        format!("{stage}: {message}")
    })
}

fn clamp_range(range: std::ops::Range<usize>, source: &str) -> std::ops::Range<usize> {
    let len = source.len();
    let start = range.start.min(len);
    let end = range.end.min(len).max(start);
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_a_parse_error_with_source_context() {
        let source = "module x\nfn main(\n";
        let err = glyph_parser::parse(source).expect_err("should fail to parse");
        let out = render_parse_error("test.glyph", source, &err, false);
        // The rendered output should reference the file and contain the
        // failing source line. Ariadne's exact glyphs vary by config so
        // we test structural properties, not byte equality.
        assert!(out.contains("test.glyph"), "missing path; got:\n{out}");
        assert!(
            out.contains("parse"),
            "missing stage tag; got:\n{out}"
        );
    }

    #[test]
    fn renders_a_resolve_error_with_source_context() {
        // Construct a ResolveError directly so the test doesn't depend
        // on whatever the resolver currently produces for a given input.
        let err = ResolveError::UnknownExportedName {
            name: "bogus".to_string(),
            module: "lib".to_string(),
            suggestion: String::new(),
            exports: Vec::new(),
            span: Span::new(9, 14),
        };
        let source = "module x\nimport lib { bogus }\n";
        let out = render_resolve_error("app.glyph", source, &err, None, false);
        assert!(out.contains("app.glyph"), "missing path; got:\n{out}");
        assert!(out.contains("bogus"), "missing offending name; got:\n{out}");
        assert!(
            out.contains("import"),
            "missing stage tag; got:\n{out}"
        );
    }

    #[test]
    fn renders_with_byte_indexing_for_multibyte_source() {
        // ariadne's default IndexType::Char would mis-align (or drop)
        // the label here: the offending span's bytes are AFTER a
        // multi-byte UTF-8 string. With IndexType::Byte the caret
        // points at the right place.
        let source = "module x\nconst MSG = \"café ☕\"\nimport lib { bogus }\n";
        let import_start = source.find("bogus").unwrap();
        let import_end = import_start + "bogus".len();
        let err = ResolveError::UnknownExportedName {
            name: "bogus".to_string(),
            module: "lib".to_string(),
            suggestion: String::new(),
            exports: Vec::new(),
            span: Span::new(import_start as u32, import_end as u32),
        };
        let out = render_resolve_error("app.glyph", source, &err, None, false);
        assert!(out.contains("bogus"), "missing offending name:\n{out}");
        // The source line that contains `bogus` must appear in the
        // rendered output. Without IndexType::Byte, ariadne's
        // get_offset_line returns None and the label (with its source
        // context) is silently dropped.
        assert!(
            out.contains("import lib { bogus }"),
            "missing source line — likely byte/char index mismatch:\n{out}"
        );
    }

    #[test]
    fn clamp_range_handles_out_of_bounds_spans() {
        let s = "abc";
        assert_eq!(clamp_range(0..3, s), 0..3);
        assert_eq!(clamp_range(0..100, s), 0..3);
        assert_eq!(clamp_range(100..200, s), 3..3);
        // Inverted span clamps to an empty range at start. The reversed range
        // is the input under test, so clippy's warning about it is the thing
        // this line exists to exercise.
        #[allow(clippy::reversed_empty_ranges)]
        let inverted = 2..1;
        assert_eq!(clamp_range(inverted, s), 2..2);
    }
}
