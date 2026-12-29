//! Generate a standard Source Map v3 from the emitter's checkpoints, so a
//! debugger, a bundler chaining maps, or `node --enable-source-maps` can trace
//! a position in the emitted `.ts` back to the original `.glyph`.
//!
//! The emitter records the `.ts` byte range of every declaration, statement
//! and expression it rendered. The start of each range becomes a mapping
//! segment from the generated (line, col) to the start of its Glyph span, and
//! the end of a range nested in another becomes a segment back to the
//! enclosing span, so code after an inner expression is not attributed to it.
//! Granularity is the expression, not the token.

use glyph_emit::MappedRange;
use std::path::{Component, Path, PathBuf};

const BASE64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Append the base64 VLQ encoding of a signed value.
fn vlq_encode(value: i64, out: &mut String) {
    // Shift the sign into the least-significant bit.
    let mut vlq: i64 = if value < 0 {
        ((-value) << 1) | 1
    } else {
        value << 1
    };
    loop {
        let mut digit = (vlq & 0b1_1111) as usize;
        vlq >>= 5;
        if vlq > 0 {
            digit |= 0b10_0000; // continuation bit
        }
        out.push(BASE64[digit] as char);
        if vlq == 0 {
            break;
        }
    }
}

/// 0-based (line, column) of `offset` bytes into `src`. Columns count UTF-16
/// code units, which is what the Source Map spec uses.
fn line_col0(src: &str, offset: usize) -> (i64, i64) {
    let clamped = offset.min(src.len());
    let mut line = 0i64;
    let mut line_start = 0usize;
    for (i, b) in src.as_bytes().iter().enumerate() {
        if i >= clamped {
            break;
        }
        if *b == b'\n' {
            line += 1;
            line_start = i + 1;
        }
    }
    let col = src[line_start..clamped].encode_utf16().count() as i64;
    (line, col)
}

/// An absolute, lexically normalized form of `p`: joined onto the current
/// directory when relative, with `.` dropped and `..` popping its parent.
/// Only the fallback for a path that cannot be canonicalized (see
/// `resolved_absolute`).
fn lexical_absolute(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The path a consumer of the map actually ends up at: `p` with every
/// symlink followed. Node realpaths a module before it resolves the module's
/// map, and Vite does the same under its default `preserveSymlinks: false`,
/// so a relative `sources` entry is resolved from the real directory, not
/// from the spelling the compiler was handed. On a Mac `temp_dir()` is
/// `/var/folders/...` and resolves to `/private/var/folders/...`, one segment
/// deeper; a path counted from the spelling walks one `..` short and names a
/// file that does not exist. Falls back to the lexical form only when the
/// path cannot be canonicalized (it does not exist).
fn resolved_absolute(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| lexical_absolute(p))
}

/// The `sources` entry for a map written at `map_path` describing
/// `glyph_path`: the `.glyph` file's path relative to the directory holding
/// the map, with `/` separators (`../src/main.glyph` for `dist/main.ts.map`).
/// The Source Map spec resolves a relative `sources` entry against the map's
/// own location, so this is the path a debugger, a bundler chaining maps, or
/// `node --enable-source-maps` opens. Both ends are canonicalized first, so
/// the path is counted between the real locations a consumer resolves from
/// and to (the map's directory must exist by then). When the two paths share
/// no root (two Windows drives) there is no relative path, and the absolute
/// one is used.
pub fn source_path_relative_to_map(map_path: &Path, glyph_path: &Path) -> String {
    let map_dir = resolved_absolute(map_path.parent().unwrap_or_else(|| Path::new(".")));
    let target = resolved_absolute(glyph_path);
    relative_path(&map_dir, &target)
}

/// `to` relative to the directory `from`, both absolute and normalized, with
/// `/` separators; the absolute `to` when they share no root.
fn relative_path(from: &Path, to: &Path) -> String {
    let from: Vec<Component> = from.components().collect();
    let to_parts: Vec<Component> = to.components().collect();
    if from.first() != to_parts.first() {
        return to.to_string_lossy().replace('\\', "/");
    }
    let common = from.iter().zip(&to_parts).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from.len() {
        parts.push("..".to_string());
    }
    for c in &to_parts[common..] {
        parts.push(c.as_os_str().to_string_lossy().into_owned());
    }
    parts.join("/")
}

/// Standard base64 with padding, for a `data:` URL.
fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(BASE64[((n >> (18 - 6 * i)) & 0b11_1111) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Replace the trailing `//# sourceMappingURL=<file>` comment of an emitted
/// `.ts` with the same map inlined as a `data:` URL. `None` when `ts` does not
/// end in a sidecar comment.
///
/// `glyph run` needs this and `glyph build` does not. `tsx` compiles each
/// `.ts` with esbuild's transform API, which chains an input map only when it
/// is inline; a sidecar is never read, so the map it hands Node stops at the
/// `.ts` and every frame names the run cache. Inlined, Node's
/// `--enable-source-maps` follows the chain back to the `.glyph`. The map's
/// `sources` entry is relative to the map file, which sits beside the `.ts`, so
/// it resolves the same inline as it does from the sidecar.
pub fn inline_sidecar_map(ts: &str, map_json: &str) -> Option<String> {
    let body = ts.strip_suffix('\n').unwrap_or(ts);
    let cut = body.rfind("//# sourceMappingURL=")?;
    if body[cut..].contains('\n') || !(cut == 0 || body[..cut].ends_with('\n')) {
        return None;
    }
    Some(format!(
        "{}//# sourceMappingURL=data:application/json;charset=utf-8;base64,{}\n",
        &body[..cut],
        base64_encode(map_json.as_bytes())
    ))
}

/// The map field that holds a hash of the emitted text, by which a later build
/// knows the `.ts` beside the map as its own and unedited (see `outputs`). The
/// `x_` prefix is the format's own for a field a reader may ignore.
pub const TEXT_HASH_KEY: &str = "x_glyph_text_hash";

/// Build the v3 source map JSON mapping `ts` back to `glyph_source`.
/// `ts_basename` is the generated file name (`main.ts`); `glyph_rel` is the
/// source path recorded in the map, relative to the map file
/// (`source_path_relative_to_map`).
pub fn build_v3_map(
    ts: &str,
    glyph_source: &str,
    glyph_rel: &str,
    ts_basename: &str,
    ranges: &[MappedRange],
) -> String {
    // (generated offset, source offset) points, in the order they take effect.
    // A later point at the same generated offset overrides an earlier one, so
    // an inner range starting where its parent starts wins.
    let mut points: Vec<(usize, usize)> = Vec::new();
    let mut sorted: Vec<&MappedRange> = ranges.iter().collect();
    sorted.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    // Ranges whose end has not been reached yet, outermost first.
    let mut open: Vec<&MappedRange> = Vec::new();
    let close_until = |open: &mut Vec<&MappedRange>, points: &mut Vec<(usize, usize)>, at: usize| {
        while let Some(top) = open.last() {
            if top.end > at {
                break;
            }
            let end = top.end;
            open.pop();
            if let Some(parent) = open.last() {
                points.push((end, parent.span.start as usize));
            }
        }
    };
    for r in sorted {
        close_until(&mut open, &mut points, r.start);
        points.push((r.start, r.span.start as usize));
        open.push(r);
    }
    close_until(&mut open, &mut points, usize::MAX);

    // (gen_line, gen_col, src_line, src_col), all 0-based. Points are already in
    // generated order; collapse each run at one generated position to its last.
    let mut segs: Vec<(i64, i64, i64, i64)> = Vec::new();
    for (gen_off, src_off) in points {
        let (gl, gc) = line_col0(ts, gen_off);
        let (sl, sc) = line_col0(glyph_source, src_off);
        match segs.last_mut() {
            Some(last) if (last.0, last.1) == (gl, gc) => *last = (gl, gc, sl, sc),
            _ => segs.push((gl, gc, sl, sc)),
        }
    }

    let mut mappings = String::new();
    let mut cur_line = 0i64;
    let mut prev_gen_col = 0i64;
    let mut prev_src_line = 0i64;
    let mut prev_src_col = 0i64;
    let mut first_on_line = true;
    for &(gl, gc, sl, sc) in &segs {
        // Advance to the segment's generated line, emitting `;` per line. The
        // generated-column delta resets at the start of each line.
        while cur_line < gl {
            mappings.push(';');
            cur_line += 1;
            prev_gen_col = 0;
            first_on_line = true;
        }
        if !first_on_line {
            mappings.push(',');
        }
        vlq_encode(gc - prev_gen_col, &mut mappings);
        vlq_encode(0, &mut mappings); // sourceIndex delta (always source 0)
        vlq_encode(sl - prev_src_line, &mut mappings);
        vlq_encode(sc - prev_src_col, &mut mappings);
        prev_gen_col = gc;
        prev_src_line = sl;
        prev_src_col = sc;
        first_on_line = false;
    }

    let value = serde_json::json!({
        "version": 3,
        "file": ts_basename,
        "sources": [glyph_rel],
        "sourcesContent": [glyph_source],
        "names": [],
        "mappings": mappings,
        TEXT_HASH_KEY: crate::outputs::text_hash(ts),
    });
    serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use glyph_ast::Span;

    #[test]
    fn vlq_encodes_known_values() {
        let mut s = String::new();
        vlq_encode(0, &mut s);
        assert_eq!(s, "A");
        s.clear();
        vlq_encode(1, &mut s);
        assert_eq!(s, "C");
        s.clear();
        vlq_encode(-1, &mut s);
        assert_eq!(s, "D");
        s.clear();
        vlq_encode(16, &mut s);
        assert_eq!(s, "gB");
    }

    /// An inner range gets its own segment at its start, and the code after it
    /// in the enclosing range maps back to the enclosing span, not to it.
    #[test]
    fn a_nested_range_maps_back_to_its_parent_after_it_ends() {
        let ts = "f(a, b);\n";
        let glyph = "f(\n  a,\n  b,\n)\n";
        let range = |start, end, span, kind| MappedRange {
            start,
            end,
            span,
            kind,
        };
        let ranges = vec![
            range(0, 8, Span::new(0, 12), glyph_emit::MappedKind::Stmt),
            range(2, 3, Span::new(5, 6), glyph_emit::MappedKind::Expr),
        ];
        let map = build_v3_map(ts, glyph, "x.glyph", "x.ts", &ranges);
        let v: serde_json::Value = serde_json::from_str(&map).expect("valid JSON");
        // col 0 -> (0,0); col 2 -> (1,2) i.e. delta +1 line +2 col; col 3 ->
        // back to (0,0) i.e. -1 line -2 col.
        assert_eq!(v["mappings"], "AAAA,EACE,CADF");
    }

    #[test]
    fn builds_a_valid_v3_map() {
        // Two ranges: ts 0..4 -> glyph 0; ts line 3 (offset 8) -> glyph line 2.
        let ts = "aaa\nbbb\nccc\n";
        let glyph = "module x\nfn f() {}\n";
        let range = |start, end, span| MappedRange {
            start,
            end,
            span,
            kind: glyph_emit::MappedKind::Stmt,
        };
        let ranges = vec![range(0, 4, Span::new(0, 3)), range(8, 12, Span::new(9, 12))];
        let map = build_v3_map(ts, glyph, "x.glyph", "x.ts", &ranges);
        let v: serde_json::Value = serde_json::from_str(&map).expect("valid JSON");
        assert_eq!(v["version"], 3);
        assert_eq!(v["sources"][0], "x.glyph");
        assert_eq!(v["sourcesContent"][0], glyph);
        // Mappings are non-empty and contain a line separator for the 3rd line.
        let m = v["mappings"].as_str().unwrap();
        assert!(!m.is_empty(), "mappings: {m}");
        assert!(m.contains(';'), "expected a line separator: {m}");
    }

    /// `sources` is relative to the map's directory, not to the source root:
    /// a map in `dist/` names `../src/main.glyph`, which is where the file is.
    /// `main.glyph` alone sent every consumer to a `dist/main.glyph` that does
    /// not exist (G614).
    #[test]
    fn the_source_path_is_relative_to_the_map_file() {
        let rel =
            |map: &str, glyph: &str| source_path_relative_to_map(Path::new(map), Path::new(glyph));
        assert_eq!(
            rel("/p/dist/main.ts.map", "/p/src/main.glyph"),
            "../src/main.glyph"
        );
        assert_eq!(
            rel("/p/dist/app/users.ts.map", "/p/src/app/users.glyph"),
            "../../src/app/users.glyph"
        );
        assert_eq!(rel("/p/src/main.ts.map", "/p/src/main.glyph"), "main.glyph");
        assert_eq!(
            rel("/p/./dist/../out/x.ts.map", "/p/src/x.glyph"),
            "../src/x.glyph"
        );
    }

    /// Through a symlink the path is counted between the real directories,
    /// because that is where Node and Vite resolve it from. A map written
    /// through `link/out`, where `link` points two levels deeper, must still
    /// lead to the `.glyph` file; counting from the spelling `link/out` walks
    /// two `..` short and names a path that does not exist.
    #[cfg(unix)]
    #[test]
    fn the_source_path_is_counted_between_real_directories() {
        let root = crate::test_support::scratch_path("glyph_srcmap_symlink");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/b/c/out")).unwrap();
        std::fs::create_dir_all(root.join("proj/src")).unwrap();
        std::fs::write(root.join("proj/src/main.glyph"), "module main\n").unwrap();
        std::os::unix::fs::symlink(root.join("a/b/c"), root.join("link")).unwrap();

        let map = root.join("link/out/main.ts.map");
        let glyph = root.join("proj/src/main.glyph");
        let rel = source_path_relative_to_map(&map, &glyph);
        assert_eq!(rel, "../../../../proj/src/main.glyph");
        // Resolved the way Node does it, from the map's real directory, the
        // entry lands on the file.
        let real_dir = map.parent().unwrap().canonicalize().unwrap();
        let landed = real_dir.join(&rel).canonicalize().expect("the source path exists");
        assert_eq!(landed, glyph.canonicalize().unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn base64_matches_the_standard_alphabet_and_padding() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn a_sidecar_comment_is_replaced_by_the_inlined_map() {
        let ts = "export const a = 1;\n\n//# sourceMappingURL=main.ts.map\n";
        let got = inline_sidecar_map(ts, "{}").expect("has a sidecar comment");
        assert_eq!(
            got,
            "export const a = 1;\n\n//# sourceMappingURL=data:application/json;charset=utf-8;base64,e30=\n"
        );
        assert_eq!(inline_sidecar_map("export const a = 1;\n", "{}"), None);
    }
}
