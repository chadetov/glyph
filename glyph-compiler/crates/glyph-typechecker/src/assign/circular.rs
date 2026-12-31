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
//! The walk follows imports (G933): with `pub type A<T> = other.B<T>` here
//! and `pub type B<T> = main.A<T>` in `other`, each module's check reports
//! its own declaration, as `tsc` reports both. A declaration in another
//! module is read through the cross-module type query, lowered on its own
//! side, so the three import spellings reach it alike.
//!
//! Not judged: a `where` refinement, and `Nullable`, whose recursive
//! argument is already E0227.

use glyph_ast::{TypeDecl, TypeExpr};
use glyph_resolver::{ResolvedRef, SymbolId, SymbolKind};

use super::Assigner;
use crate::ty::Ty;
use crate::TypeError;
use glyph_ast::Decl;

/// A declaration in some module, by its module key and name: the address
/// the cross-module type query takes.
type DeclKey = (String, String);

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
        let mut imported = Vec::new();
        if self.reaches_through_names(target, &td.body, &mut visiting, &mut imported) {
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
    fn reaches_through_names(
        &self,
        target: usize,
        te: &TypeExpr,
        visiting: &mut Vec<usize>,
        imported: &mut Vec<DeclKey>,
    ) -> bool {
        match te {
            TypeExpr::Path { .. } => match self.local_type_decl_at(te) {
                Some(idx) => self.reaches_through_decl(target, idx, visiting, imported),
                // A declaration in another module, under any import spelling.
                None => self.reaches_through_ty(target, &self.lowerer.lower(te), imported),
            },
            TypeExpr::Generic { base, args, .. } => {
                if let Some(name) = self.prelude_type_name(base) {
                    // An array defers its element; the aliases resolve their
                    // arguments to be instantiated. `Nullable` is E0227's.
                    return match name.as_str() {
                        "Option" | "Result" | "Record" => args
                            .iter()
                            .any(|a| self.reaches_through_names(target, a, visiting, imported)),
                        _ => false,
                    };
                }
                let through_base = match self.local_type_decl_at(base) {
                    // A declared generic type, of any body, is a TypeScript
                    // alias applied to its arguments.
                    Some(idx) => self.reaches_through_decl(target, idx, visiting, imported),
                    None => match self.lowerer.lower(base) {
                        base @ Ty::Imported { .. } => self.reaches_through_ty(target, &base, imported),
                        _ => return false,
                    },
                };
                through_base
                    || args
                        .iter()
                        .any(|a| self.reaches_through_names(target, a, visiting, imported))
            }
            _ => false,
        }
    }

    /// Whether the declaration `idx` is `target`, or is a second name or a
    /// generic alias whose body reaches it.
    fn reaches_through_decl(
        &self,
        target: usize,
        idx: usize,
        visiting: &mut Vec<usize>,
        imported: &mut Vec<DeclKey>,
    ) -> bool {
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
        let found = self.reaches_through_names(target, &td.body, visiting, imported);
        visiting.pop();
        found
    }

    /// The same walk over a type lowered on another module's side, where a
    /// declaration is a `Ty::Imported` and this module's own declarations
    /// come back under this module's key. `target` is reached when the walk
    /// comes back to it by that key.
    fn reaches_through_ty(&self, target: usize, ty: &Ty, imported: &mut Vec<DeclKey>) -> bool {
        match ty {
            Ty::Imported { module, name } => {
                let key = (module.as_str().to_string(), name.to_string());
                let Some(Decl::Type(td)) = self.module.items.get(target) else {
                    return false;
                };
                if key.0 == self.own_module_key() && key.1 == td.name.as_ref() {
                    return true;
                }
                if imported.contains(&key) {
                    return false;
                }
                let Some(decl) = self.decl_ty_resolver.imported_type_decl(&key.0, &key.1) else {
                    return false;
                };
                if decl.refined || !matches!(decl.body, Ty::Imported { .. } | Ty::App { .. }) {
                    return false;
                }
                imported.push(key);
                let found = self.reaches_through_ty(target, &decl.body, imported);
                imported.pop();
                found
            }
            Ty::App { base, args } => match base.as_ref() {
                Ty::Named { symbol, path } => {
                    let Some(name) = path.last().map(|n| n.as_ref()) else {
                        return false;
                    };
                    let prelude = self.lowerer.prelude.lookup(name) == Some(SymbolId(symbol.0));
                    prelude
                        && matches!(name, "Option" | "Result" | "Record")
                        && args.iter().any(|a| self.reaches_through_ty(target, a, imported))
                }
                Ty::Imported { .. } => {
                    self.reaches_through_ty(target, base, imported)
                        || args.iter().any(|a| self.reaches_through_ty(target, a, imported))
                }
                _ => false,
            },
            _ => false,
        }
    }
}
