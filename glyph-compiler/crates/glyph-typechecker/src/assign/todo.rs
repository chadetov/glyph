//! E0273: a use of the prelude `todo` (D105).
//!
//! `glyph refactor` writes `todo("...")` as the body of each arm it adds for
//! a new variant, where only the author knows the value:
//!
//! ```text
//! Refunded(_) => todo("Refunded: write this arm"),   // E0273
//! ```
//!
//! Every use is an error, so a program holding one never builds. The report
//! is made where the name resolves to the prelude entry, in `assign.rs`, and
//! the payload the arm is built from is kept by `note_todo_payload`.

#[cfg(test)]
mod tests {
    use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};

    use crate::{assign_types, DiagnosticDecl, TypeError};

    fn errors(src: &str) -> Vec<TypeError> {
        let m = glyph_parser::parse(src).expect("parse failed");
        let syms = collect_module_symbols(&m).unwrap();
        let prelude = build_prelude();
        let (resolved, _errs) = resolve_module(&m, syms, &prelude);
        assign_types(&m, &resolved, &prelude).1
    }

    const PAY: &str = "module m\ntype Info = { id: string, }\ntype Pay =\n  | Paid\n  | Refunded(Info)\n  | Voided(string)\n";

    /// One E0273 per use and nothing else: the call is `-> never`, so the
    /// arm diverges and the `match` keeps the other arms' type.
    #[test]
    fn each_use_is_one_error_and_nothing_else() {
        let src = format!(
            "{PAY}fn label(p: Pay) -> string {{\n  return match p {{\n    Paid => \"paid\",\n    Refunded(_) => todo(\"Refunded: write this arm\"),\n    Voided(_) => todo(\"v\"),\n  }}\n}}\n"
        );
        let errs = errors(&src);
        let codes: Vec<&str> = errs.iter().map(|e| e.code()).collect();
        assert_eq!(codes, ["E0273", "E0273"], "{errs:?}");
        assert!(errs.iter().all(|e| e.severity() == crate::Severity::Error));
        assert!(errs[0].to_string().contains("todo(\"Refunded: write this arm\")"), "{}", errs[0]);
        // The first arm's variant carries a declared record, which the next
        // query describes; the second carries a `string`, which has none.
        assert_eq!(errs[0].cause(), Some(&DiagnosticDecl::Local { name: "Info".to_string() }));
        assert_eq!(errs[1].cause(), None);
    }

    /// A use that is not an arm's body is the same error, with no payload.
    #[test]
    fn a_value_position_is_the_same_error() {
        let errs = errors("module m\nfn n() -> int {\n  let x: int = todo(\"count\")\n  return x\n}\n");
        let codes: Vec<&str> = errs.iter().map(|e| e.code()).collect();
        assert_eq!(codes, ["E0273"], "{errs:?}");
        assert_eq!(errs[0].cause(), None);
    }

    /// `todo` is not reserved: a module's own declaration and a local
    /// binding shadow the prelude entry and draw nothing.
    #[test]
    fn a_declared_or_local_todo_is_an_ordinary_name() {
        let declared = errors("module m\nfn todo(s: string) -> int {\n  return 1\n}\nfn n() -> int {\n  return todo(\"x\")\n}\n");
        assert!(declared.iter().all(|e| e.code() != "E0273"), "{declared:?}");
        let local = errors("module m\nfn n() -> int {\n  let todo = 3\n  return todo\n}\n");
        assert!(local.iter().all(|e| e.code() != "E0273"), "{local:?}");
    }
}
