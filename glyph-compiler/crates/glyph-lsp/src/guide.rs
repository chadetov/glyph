//! The agent guide: a short core document, and the full reference cut into
//! topics.
//!
//! `glyph llms` used to print the whole of `AGENTS.md`, and agent harnesses
//! put whatever it prints into the model's context on every turn. Most of it
//! is reference an agent needs once, for one module, if at all. So the default
//! is now the core guide (`docs/reference/agent-guide.md`): the workflow, when
//! to reach for each tool, the rules that most often trip people, and the
//! common errors. The rest is one topic away.
//!
//! The topics are cut from `AGENTS.md` by its own headings, so nothing is
//! written twice and nothing can be left out: every byte of the full reference
//! belongs to exactly one leaf topic, in order. A section the table below does
//! not name still becomes a topic, under a name derived from its heading; a
//! test in `glyph-cli` fails until the table names it.
//!
//! Two parts of the core guide are rendered here rather than written in the
//! file, because they are facts about this binary: the tool list, from
//! [`crate::mcp::tool_when`] and the tool catalogue the server serves, and the
//! topic names, from the cut below.

use crate::mcp;

/// The full reference, `AGENTS.md`, embedded so it prints with no checkout.
pub const FULL: &str = include_str!("../../../../AGENTS.md");

/// The core guide's source. Two marker lines in it are replaced when it is
/// rendered; see [`core`].
pub const CORE_SOURCE: &str = include_str!("../../../../docs/reference/agent-guide.md");

/// Replaced by one line per MCP tool.
pub const TOOLS_MARKER: &str = "<!-- glyph:tools -->";
/// Replaced by the topic names.
pub const TOPICS_MARKER: &str = "<!-- glyph:topics -->";

/// The `##` sections whose `###` subsections are topics of their own. Every
/// other `##` section is one topic, subsections included.
const SPLIT: &[&str] = &[
    "## Syntax cheat-sheet",
    "## The standard library",
    "## Diagnostic codes",
];

/// A topic name for each heading that starts a topic. A `### std/...` heading
/// needs no row: its topic is the first `std/` path it names, and every other
/// `std/` path in it is an alias (`std/storage` reaches the `std/dom` topic).
///
/// The heading of a split section names a group (the whole section) when the
/// section has no text of its own before its first subsection, and names the
/// intro as a leaf when it has.
pub const NAMES: &[(&str, &str)] = &[
    ("# Glyph for agents", "overview"),
    ("## What Glyph is", "about"),
    ("## Install and run", "install"),
    ("## The canonical program shape", "program-shape"),
    ("## Syntax cheat-sheet", "syntax"),
    ("### Bindings (`let` / `const`) and mutation (`mut`)", "bindings"),
    ("### `match` is the only conditional", "match"),
    ("### Loops (`for` / `loop`)", "loops"),
    ("### Closures", "closures"),
    ("### `Result` / `Option` and the `?` operator", "result-option"),
    ("### Record literals and sum types", "records"),
    ("### JSX (components)", "jsx"),
    ("### Template strings", "strings"),
    ("## The standard library", "stdlib"),
    ("### Prelude — available with no import", "prelude"),
    ("### Runtime validators (`T.parse` / `T.is` / `T.schema`)", "validators"),
    ("## Importing external code (npm packages and Node builtins)", "imports"),
    ("## The `glyph` key in package.json", "package-json"),
    ("## The execution model", "execution"),
    ("## Running Glyph in a browser page", "browser"),
    ("## Testing", "testing"),
    ("## Gotchas (read these once, save an hour)", "gotchas"),
    ("## Diagnostic codes", "diagnostics"),
    ("### A diagnostic in the self-correction loop", "diagnostic-json"),
    ("### `glyph check --agent`: the same object, plus what the next edit needs", "check-agent"),
    ("### `glyph fix`: the repairs the compiler fully determines", "fix"),
    ("## Recipes by task (copy, adapt)", "recipes"),
    ("## Where to go deeper", "deeper"),
];

/// Names a topic may not take, because they mean something else to the
/// command line and the resource list.
pub const RESERVED: &[&str] = &["core", "full"];

/// One topic: a contiguous slice of the full reference.
#[derive(Debug, Clone)]
pub struct Topic {
    pub name: String,
    /// Other names that reach the same topic (`std/storage` for `std/dom`).
    pub aliases: Vec<String>,
    /// The heading that starts it, without the `#` marks.
    pub title: String,
    /// The heading line exactly as written, `#` marks included.
    pub heading: String,
    /// Whether the name was derived from the heading rather than read from
    /// [`NAMES`] or the `std/` rule. A test fails while any is.
    pub derived: bool,
    /// The leaf topics it spans: itself alone for a leaf, its members for a
    /// group.
    pub members: Vec<String>,
    pub text: &'static str,
}

impl Topic {
    pub fn is_group(&self) -> bool {
        self.members.len() > 1 || self.members.first().is_some_and(|m| m != &self.name)
    }
}

/// The headings of `text` at line start and outside code fences, as
/// `(byte offset, level, line)`.
fn headings(text: &'static str) -> Vec<(usize, usize, &'static str)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if bare.trim_start().starts_with("```") {
            in_fence = !in_fence;
        } else if !in_fence {
            let level = bare.bytes().take_while(|b| *b == b'#').count();
            if (1..=3).contains(&level) && bare.as_bytes().get(level) == Some(&b' ') {
                out.push((at, level, bare));
            }
        }
        at += line.len();
    }
    out
}

/// The name a heading's topic takes, its aliases, and whether it was derived.
fn name_of(heading: &str) -> (String, Vec<String>, bool) {
    if let Some((_, name)) = NAMES.iter().find(|(h, _)| *h == heading) {
        return (name.to_string(), Vec::new(), false);
    }
    let title = heading.trim_start_matches('#').trim();
    if title.starts_with("std/") {
        let paths: Vec<String> = title
            .split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
            .filter(|w| w.starts_with("std/") && w.len() > 4)
            .map(str::to_string)
            .collect();
        if let Some((first, rest)) = paths.split_first() {
            return (first.clone(), rest.to_vec(), false);
        }
    }
    let mut slug = String::new();
    for c in title.chars() {
        match c.is_ascii_alphanumeric() {
            true => slug.push(c.to_ascii_lowercase()),
            false if !slug.is_empty() && !slug.ends_with('-') => slug.push('-'),
            false => {}
        }
    }
    (slug.trim_end_matches('-').to_string(), Vec::new(), true)
}

/// Every topic of the full reference: the leaves in document order, which
/// together are the whole document, followed by the groups.
pub fn topics() -> Vec<Topic> {
    topics_of(FULL)
}

/// [`topics`] over any document, so the cut can be tested on a small one.
pub fn topics_of(text: &'static str) -> Vec<Topic> {
    let heads = headings(text);
    // The boundaries: every `##`, and every `###` inside a split section.
    // Each is (offset, heading line).
    let mut cuts: Vec<(usize, &'static str)> = Vec::new();
    let mut in_split = false;
    for &(at, level, line) in &heads {
        match level {
            2 => {
                in_split = SPLIT.contains(&line);
                cuts.push((at, line));
            }
            3 if in_split => cuts.push((at, line)),
            _ => {}
        }
    }

    // The first leaf runs from the top of the document to the first cut, and
    // is named by the document's own title.
    let title_line = heads
        .iter()
        .find(|(_, level, _)| *level == 1)
        .map(|(_, _, line)| *line)
        .unwrap_or("# Glyph for agents");
    let mut spans: Vec<(usize, &'static str)> = vec![(0, title_line)];
    spans.extend(cuts.iter().copied().filter(|(at, _)| *at > 0));

    let mut leaves: Vec<Topic> = Vec::new();
    let mut groups: Vec<Topic> = Vec::new();
    // A split section whose heading has nothing of its own before its first
    // subsection: the heading goes with that subsection, and the section is a
    // group of the leaves it holds.
    let mut pending: Option<(&'static str, usize)> = None;
    let mut open: Option<(Topic, usize)> = None;

    for (i, &(start, line)) in spans.iter().enumerate() {
        let end = spans.get(i + 1).map(|(at, _)| *at).unwrap_or(text.len());
        let level = line.bytes().take_while(|b| *b == b'#').count();
        if level == 2 {
            if let Some((mut group, group_start)) = open.take() {
                group.text = &text[group_start..start];
                groups.push(group);
            }
        }
        let own = text[start..end].split_once('\n').map(|(_, rest)| rest).unwrap_or("");
        if level == 2 && SPLIT.contains(&line) && own.trim().is_empty() {
            pending = Some((line, start));
            continue;
        }
        let leaf_start = match pending.take() {
            Some((group_line, group_start)) => {
                let (name, aliases, derived) = name_of(group_line);
                let group = Topic {
                    name,
                    aliases,
                    title: group_line.trim_start_matches('#').trim().to_string(),
                    heading: group_line.to_string(),
                    derived,
                    members: Vec::new(),
                    // Cut to its end when the next section opens.
                    text: &text[group_start..],
                };
                open = Some((group, group_start));
                group_start
            }
            None => start,
        };
        let (name, aliases, derived) = name_of(line);
        if let Some((group, _)) = open.as_mut() {
            group.members.push(name.clone());
        }
        leaves.push(Topic {
            members: vec![name.clone()],
            name,
            aliases,
            title: line.trim_start_matches('#').trim().to_string(),
            heading: line.to_string(),
            derived,
            text: &text[leaf_start..end],
        });
    }
    if let Some((group, _)) = open.take() {
        groups.push(group);
    }
    leaves.extend(groups);
    leaves
}

/// The topic a name or alias reaches.
pub fn topic(name: &str) -> Option<Topic> {
    topics()
        .into_iter()
        .find(|t| t.name == name || t.aliases.iter().any(|a| a == name))
}

/// The core guide, with the tool list and the topic names filled in.
pub fn core() -> String {
    CORE_SOURCE
        .replace(TOOLS_MARKER, &tool_lines())
        .replace(TOPICS_MARKER, &topic_line())
}

/// One line per tool the server serves, in the order it serves them: the MCP
/// name, the `glyph query` verb, and when to use it.
fn tool_lines() -> String {
    let specs = mcp::tool_specs();
    let tools = specs.as_array().cloned().unwrap_or_default();
    tools
        .iter()
        .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string))
        .map(|name| {
            let verb = name.strip_prefix("glyph_").unwrap_or(&name).to_string();
            let when = mcp::tool_when(&name).unwrap_or("");
            format!("- `{name}` (`glyph query {verb}`). {when}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The topic names, groups first, then the leaves in document order.
fn topic_line() -> String {
    let all = topics();
    let groups: Vec<&str> = all.iter().filter(|t| t.is_group()).map(|t| t.name.as_str()).collect();
    let leaves: Vec<&str> = all.iter().filter(|t| !t.is_group()).map(|t| t.name.as_str()).collect();
    let mut out = String::new();
    if !groups.is_empty() {
        out.push_str(&format!(
            "Whole sections: {}.\n\n",
            groups.iter().map(|g| format!("`{g}`")).collect::<Vec<_>>().join(", ")
        ));
    }
    out.push_str(&format!(
        "Topics: {}.",
        leaves.iter().map(|l| format!("`{l}`")).collect::<Vec<_>>().join(", ")
    ));
    out
}

/// What `glyph llms --list-topics` prints: one line per topic, with its size,
/// so an agent can tell a 2 KB topic from a 50 KB one before asking.
pub fn listing() -> String {
    let all = topics();
    let width = all.iter().map(|t| t.name.len()).max().unwrap_or(0);
    let mut out = String::new();
    for t in &all {
        let what = match t.is_group() {
            true => format!("{} (all of: {})", t.title, t.members.join(", ")),
            false => t.title.clone(),
        };
        let aliases = match t.aliases.is_empty() {
            true => String::new(),
            false => format!(" [also: {}]", t.aliases.join(", ")),
        };
        out.push_str(&format!("{:<width$}  {:>6}  {what}{aliases}\n", t.name, t.text.len()));
    }
    out
}
