//! E0278: a type declaration that reaches itself through names alone
//! (G924, and the pure cycle G455's coinduction would otherwise accept).
//!
//! ```text
//! type A<T> = B<T>
//! type B<T> = A<T>          // E0278 at `A` and at `B`
//! type F = Option<F>        // E0278: `Option<F>` needs `F` to be resolved first
//! type T = Array<T>         // accepted: an array defers its element
//! type N = { kids: Array<N>, }   // accepted: a record is a constructor
//! ```
//!
//! `tsc` resolves a type alias by resolving its body, and it defers that only
//! inside an object type (a record, a tagged union's variants, a function
//! type) or an array's element. An alias whose body reaches the alias again
//! through second names and generic aliases alone (`Option`, `Result`,
//! `Record`, or a declared generic type applied to it) is TS2456, "Type alias
//! circularly references itself", at the declaration. Glyph refuses the same
//! declarations, at the same place. A recursive type that goes through a
//! constructor stays accepted and is compared coinductively (G455).
//!
//! Not judged: a declaration in another module (each module's own
//! declarations are checked there), a `where` refinement, and `Nullable`,
//! whose recursive argument is already E0227.

use glyph_ast::{TypeDecl, TypeExpr};
use glyph_resolver::{ResolvedRef, SymbolKind};

use super::Assigner;
use crate::TypeError;
use glyph_ast::Decl;

impl Assigner<'_> {
    /// E0278 on the declaration `td`, when its body reaches it again through
    /// names alone.
    pub(super) fn check_circular_decl(&mut self, td: &TypeDecl) {
        if td.refinement.is_some() || !matches!(td.body, TypeExpr::Path { .. } | TypeExpr::Generic { .. }) {
            return;
        }
        let Some(target) = self.module.items.iter().position(|d| matches!(d, Decl::Type(t) if std::ptr::eq(t, td))) else {
            return;
        };
        let mut visiting = vec![target];
        if self.reaches_through_names(target, &td.body, &mut visiting) {
            self.errors.push(TypeError::CircularTypeDecl {
                name: td.name.to_string(),
                span: td.span,
            });
        }
    }

    /// The local type declaration a single-segment path names.
    fn local_type_decl_at(&self, te: &TypeExpr) -> Option<usize> {
        let TypeExpr::Path { segments, span } = te else {
            return None;
        };
        if segments.len() != 1 {
            return None;
        }
        let Some(ResolvedRef::Module(id)) = self.resolved.resolutions.get(*span) else {
            return None;
        };
        match self.resolved.symbols.table.get(id)?.kind {
            SymbolKind::Type { decl_idx } => Some(decl_idx as usize),
            _ => None,
        }
    }

    /// The prelude type a single-segment path names (`Option`, `Array`).
    fn prelude_type_name(&self, te: &TypeExpr) -> Option<String> {
        let TypeExpr::Path { segments, span } = te else {
            return None;
        };
        if segments.len() != 1 {
            return None;
        }
        let Some(ResolvedRef::Prelude(id)) = self.resolved.resolutions.get(*span) else {
            return None;
        };
        Some(self.lowerer.prelude.table.get(id)?.name.to_string())
    }

    /// Whether resolving `te` eagerly, as `tsc` resolves an alias body,
    /// reaches the declaration `target`.
    fn reaches_through_names(&self, target: usize, te: &TypeExpr, visiting: &mut Vec<usize>) -> bool {
        match te {
            TypeExpr::Path { .. } => match self.local_type_decl_at(te) {
                Some(idx) => self.reaches_through_decl(target, idx, visiting),
                None => false,
            },
            TypeExpr::Generic { base, args, .. } => {
                if let Some(name) = self.prelude_type_name(base) {
                    // An array defers its element; the aliases resolve their
                    // arguments to be instantiated. `Nullable` is E0227's.
                    return match name.as_str() {
                        "Option" | "Result" | "Record" => {
                            args.iter().any(|a| self.reaches_through_names(target, a, visiting))
                        }
                        _ => false,
                    };
                }
                match self.local_type_decl_at(base) {
                    // A declared generic type, of any body, is a TypeScript
                    // alias applied to its arguments.
                    Some(idx) => {
                        self.reaches_through_decl(target, idx, visiting)
                            || args.iter().any(|a| self.reaches_through_names(target, a, visiting))
                    }
                    None => false,
                }
            }
            _ => false,
        }
    }

    /// Whether the declaration `idx` is `target`, or is a second name or a
    /// generic alias whose body reaches it.
    fn reaches_through_decl(&self, target: usize, idx: usize, visiting: &mut Vec<usize>) -> bool {
        if idx == target {
            return true;
        }
        if visiting.contains(&idx) {
            return false;
        }
        let Some(Decl::Type(td)) = self.module.items.get(idx) else {
            return false;
        };
        if td.refinement.is_some() || !matches!(td.body, TypeExpr::Path { .. } | TypeExpr::Generic { .. }) {
            return false;
        }
        visiting.push(idx);
        let found = self.reaches_through_names(target, &td.body, visiting);
        visiting.pop();
        found
    }
}
