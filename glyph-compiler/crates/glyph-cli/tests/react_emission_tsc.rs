//! The element helpers keep `tsc`'s refusals (D86, record 209 condition 2).
//!
//! Elements are emitted through `__glyph_el` / `__glyph_els`, typed wrappers
//! over `react/jsx-runtime`. A wrapper typed loosely lets `tsc` accept props
//! the component does not take: with `props: P` alone, `P` is read from the
//! object literal and the excess-property check switches off, and a component
//! whose parameter is `unknown` or an unbounded type parameter takes anything.
//! The R5 spike measured exactly that on two of these cases. `tsc` is Glyph's
//! second line wherever its own checker does not judge, so each case below,
//! refused by Glyph first, must still draw its own refusal from `tsc` on the
//! emitted TypeScript. The emitter is run on the refused program directly, since a
//! build never emits one.
//!
//! The types are React's own, from `examples/apps/todo/node_modules` (`npm ci`
//! there). Missing them, or `tsc`, is a skip locally and a failure under CI.

mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use glyph_cli::test_support::{require, tool_missing};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

/// Each case with the refusal `tsc` makes on its emitted TypeScript. Each is a
/// `tests/negative` case, file or directory. The code is asserted exactly: a
/// case that drew some other error would no longer show `tsc` refusing what
/// Glyph refuses. The two TS1117 cases are E0263's (D94): if the emitter ever
/// merged a duplicate key, last one winning, `tsc` would go quiet there.
const PINNED: [(&str, &str); 14] = [
    ("jsx_attribute_outside_union", "TS2769"),
    ("jsx_element_missing_required_prop", "TS2769"),
    ("undeclared_jsx_attribute", "TS2769"),
    ("imported_component_jsx_attribute", "TS2769"),
    ("namespace_component_jsx_attribute", "TS2769"),
    ("aliased_namespace_component_jsx_attribute", "TS2769"),
    ("component_param_not_a_record", "TS2769"),
    ("component_param_unknown", "TS2769"),
    ("component_param_unbounded_type_parameter", "TS2769"),
    ("jsx_attribute_beside_every_required_prop", "TS2769"),
    ("jsx_children_without_a_children_field", "TS2769"),
    ("jsx_spread_carries_key", "TS2769"),
    ("jsx_attribute_written_twice", "TS1117"),
    ("jsx_children_attribute_beside_written_children", "TS1117"),
];

fn emit(src: &str, module_path: &str, modules: &BTreeSet<String>) -> String {
    let m = glyph_parser::parse(src).unwrap_or_else(|e| panic!("parse {module_path}: {e:?}"));
    let syms = glyph_resolver::collect_module_symbols(&m).expect("collect symbols");
    let prelude = glyph_resolver::build_prelude();
    let (resolved, _) = glyph_resolver::resolve_module(&m, syms, &prelude);
    let (tm, _) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    let ctx = glyph_emit::EmitContext {
        module_path,
        project_modules: modules,
        ..glyph_emit::EmitContext::single()
    };
    glyph_emit::emit_module(&m, &resolved, &tm, &prelude, ctx)
        .unwrap_or_else(|e| panic!("emit {module_path}: {e:?}"))
}

/// Emit one case's modules into a fresh out directory beside React's types,
/// and return what `tsc` printed and whether it passed.
fn tsc_on(case: &str, modules: &[(String, String)]) -> (bool, String) {
    let out = support::Scratch::new(&format!("glyph_react_tsc_{case}"));
    let names: BTreeSet<String> = modules.iter().map(|(n, _)| n.clone()).collect();
    let mut emitted = Vec::new();
    for (name, src) in modules {
        let rel = format!("{name}.ts");
        std::fs::write(out.join(&rel), emit(src, name, &names)).unwrap();
        emitted.push(rel);
    }
    let src = out.join("__src");
    std::fs::create_dir_all(&src).unwrap();
    let todo = repo().join("examples/apps/todo");
    glyph_cli::runtime::write_build_support(&out, &src, &todo, &[], &emitted).unwrap();
    let tsc = std::process::Command::new("tsc")
        .args(["-p", "tsconfig.json"])
        .current_dir(&out)
        .output()
        .expect("run tsc");
    let text = String::from_utf8_lossy(&tsc.stdout).into_owned();
    (tsc.status.success(), text)
}

fn case_modules(case: &str) -> Vec<(String, String)> {
    let neg = repo().join("tests/negative");
    let dir = neg.join(case);
    if dir.is_dir() {
        let mut out: Vec<(String, String)> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("glyph"))
            .map(|p| {
                let name = p.file_stem().unwrap().to_string_lossy().into_owned();
                (name, std::fs::read_to_string(&p).unwrap())
            })
            .collect();
        out.sort();
        out
    } else {
        let file = neg.join(format!("{case}.glyph"));
        vec![(case.to_string(), std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{file:?}: {e}")))]
    }
}

fn react_available() -> bool {
    if !require("tsc") {
        return false;
    }
    if !repo().join("examples/apps/todo/node_modules/@types/react").is_dir() {
        tool_missing("React's types (run `npm ci` in examples/apps/todo)");
        return false;
    }
    true
}

#[test]
fn every_pinned_negative_still_draws_its_tsc_refusal() {
    if !react_available() {
        return;
    }
    let mut lost = Vec::new();
    for (case, code) in PINNED {
        let (ok, text) = tsc_on(case, &case_modules(case));
        if ok || !text.contains(&format!("error {code}")) {
            lost.push(format!("{case}: tsc {}\n{text}", if ok { "passed".to_string() } else { format!("drew no {code}") }));
        }
    }
    assert!(lost.is_empty(), "the element helpers lost tsc's refusal:\n{}", lost.join("\n"));
}

/// The intended change: a required `children` filled by text written between
/// the tags compiles, under `tsc` as under Glyph. So do the shapes beside it
/// that must keep compiling: two children through `jsxs`, a keyed `<for>`, a
/// fragment, a bounded generic component, and a `data-*` attribute of any
/// value on an HTML element, which React's own table does not list. A
/// misspelled attribute beside one is still refused.
#[test]
fn required_children_written_between_tags_pass_tsc() {
    if !react_available() {
        return;
    }
    let src = "module app\n\
        type HasLabel = { label: string }\n\
        component Card(props: { title: string, children: Component }) {\n  return <div>{props.title}{props.children}</div>\n}\n\
        component Show<T: HasLabel>(p: T) {\n  return <p>{p.label}</p>\n}\n\
        pub component App(props: { xs: Array<string> }) {\n  return <>\n    <Card title=\"x\">hello</Card>\n    <Card title=\"y\"><b>a</b> and more</Card>\n    <ul>\n      <for x in={props.xs} key={x}>\n        <li>{x}</li>\n      </for>\n    </ul>\n    <Show label=\"s\" />\n  </>\n}\n\
        pub component Row(props: { id: string, n: int, on: bool }) {\n  return <li data-id={props.id} data-testid=\"row\" class=\"r\" on_click={fn(e) { e.preventDefault() }}>\n    <b data-n={props.n} data-on={props.on}>{props.id}</b>\n    text\n  </li>\n}\n";
    let (ok, text) = tsc_on("positive", &[("app".to_string(), src.to_string())]);
    assert!(ok, "{text}");

    for attr in ["titel", "aria-lable", "dat-id"] {
        let src = format!(
            "module app\npub component Row(props: {{ id: string }}) {{\n  return <li data-id={{props.id}} {attr}=\"x\">{{props.id}}</li>\n}}\n"
        );
        let (ok, text) = tsc_on("misspelled", &[("app".to_string(), src)]);
        assert!(!ok && text.contains("error TS2769"), "{attr}:\n{text}");
    }
}

/// A build that renders an element needs `react/jsx-runtime`, which React has
/// shipped since 16.14 (G713). The floor is whether the module resolves, not
/// the major version: React 16.14's `jsx-runtime.js` is accepted, and a React
/// without it is refused with a message rather than left to fail at load. A
/// build that renders nothing does not look at React at all.
#[test]
fn a_build_that_renders_elements_needs_react_jsx_runtime() {
    let root = support::Scratch::new("glyph_react16");
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(root.join("node_modules/react")).unwrap();
    std::fs::write(root.join("node_modules/react/package.json"), "{ \"name\": \"react\", \"version\": \"16.13.1\" }\n").unwrap();
    std::fs::write(src.join("app.glyph"), "module app\n\npub component App() {\n  return <p>hi</p>\n}\n").unwrap();
    let err = glyph_cli::build::build_project_inner(&src, &root.join("out"), false)
        .expect_err("a React with no jsx-runtime is refused");
    let msg = err.to_string();
    assert!(msg.contains("React 16.13.1") && msg.contains("16.14 or later"), "{msg}");

    std::fs::write(root.join("node_modules/react/package.json"), "{ \"name\": \"react\", \"version\": \"16.14.0\" }\n").unwrap();
    std::fs::write(root.join("node_modules/react/jsx-runtime.js"), "module.exports = {};\n").unwrap();
    let report = glyph_cli::build::build_project_inner(&src, &root.join("out16"), false).expect("React 16.14 ships jsx-runtime");
    assert_eq!(report.error_count, 0);

    std::fs::write(src.join("app.glyph"), "module app\n\npub fn n() -> number {\n  return 1\n}\n").unwrap();
    let report = glyph_cli::build::build_project_inner(&src, &root.join("out2"), false).expect("no element, no React check");
    assert_eq!(report.error_count, 0);
    assert!(!root.join("out2/.glyph-runtime/internal/react.ts").exists(), "no element, no helpers");
}
