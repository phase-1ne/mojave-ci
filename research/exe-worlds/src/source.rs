//! What a function's source says: the words it takes and answers, what it compares them with and the
//! functions it calls, read from the engine crates' text.

use crate::world::{CODE, RDATA};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const MARK_NATIVE: &str = "// Typed from ";
const MARK_TRANSLATION: &str = "// Translated from ";

/// What a function's source says, with the helpers of its file it calls.
#[derive(Default, Clone)]
pub struct Source {
    pub name: String,
    /// The type it answers, "" for none.
    pub ret: String,
    /// Whether each word it takes is a pointer (`Ptr`, a reference), when its signature says.
    pub params: Option<Vec<bool>>,
    /// The literals it compares with (`==`, `<`, a match arm, a range's end).
    pub compared: BTreeSet<u32>,
    pub callees: BTreeSet<u32>,
}

/// Where each function's marker is, native and translated: file and byte.
pub struct Index {
    pub native: HashMap<u32, (PathBuf, usize)>,
    pub translation: HashMap<u32, (PathBuf, usize)>,
}

pub static INDEX: LazyLock<Index> = LazyLock::new(|| {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates");
    let mut paths = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&crates) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("engine-") {
                files(&entry.path().join("src"), &mut paths);
            }
        }
    }
    let mut index = Index {
        native: HashMap::new(),
        translation: HashMap::new(),
    };
    for path in paths {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (marker, map) in [
            (MARK_NATIVE, &mut index.native),
            (MARK_TRANSLATION, &mut index.translation),
        ] {
            for (at, _) in text.match_indices(marker) {
                if let Some(addr) = address_after(&text[at..], marker) {
                    map.entry(addr).or_insert_with(|| (path.clone(), at));
                }
            }
        }
    }
    index
});

pub fn source_of(map: &HashMap<u32, (PathBuf, usize)>, addr: u32) -> Source {
    map.get(&addr)
        .map(|(path, at)| source_at(path, *at))
        .unwrap_or_default()
}

/// The source of the function whose marker is at byte `offset` of the file at `path`.
fn source_at(path: &Path, offset: usize) -> Source {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Source::default();
    };
    let named = constants(&text);
    let lines: Vec<&str> = text.lines().collect();
    let start = text[..offset.min(text.len())].matches('\n').count();
    let end = body_end(&lines, start + 1);
    let helpers = helper_fns(&lines);
    let mut source = Source::default();
    if let Some(k) = (start + 1..end).find(|&k| top_fn_name(lines[k]).is_some()) {
        source.name = top_fn_name(lines[k]).unwrap_or("").to_string();
        source.params = params(&lines[k..end]);
        let head: String = (lines[k..end].iter())
            .map(|l| l.split("//").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join(" ");
        let head = head.split('{').next().unwrap_or("");
        source.ret = head
            .rsplit_once("->")
            .map_or(String::new(), |(_, t)| t.trim().to_string());
    }
    let mut seen = HashSet::new();
    collect(
        &lines,
        (start + 1, end),
        &named,
        &helpers,
        &mut seen,
        &mut source,
    );
    source
}

/// Adds the literals and callees of the lines `from..to`, and of the helpers they name, to `source`.
fn collect(
    lines: &[&str],
    (from, to): (usize, usize),
    named: &BTreeMap<String, u32>,
    helpers: &HashMap<&str, (usize, usize)>,
    seen: &mut HashSet<String>,
    source: &mut Source,
) {
    for line in &lines[from.min(lines.len())..to.min(lines.len())] {
        let (names, mut numbers) = tokens(line);
        for &(name, compared) in &names {
            if let Some(&v) = named.get(name) {
                numbers.push((v, compared));
            }
            if let Some(&(a, b)) = helpers.get(name) {
                if seen.insert(name.to_string()) {
                    collect(lines, (a + 1, b), named, helpers, seen, source);
                }
            }
        }
        for (v, compared) in numbers {
            if CODE.contains(&v) {
                source.callees.insert(v);
            } else if compared && !RDATA.contains(&v) {
                source.compared.insert(v);
            }
        }
    }
}

/// The words a signature takes (`e: &mut Engine` first, then each parameter; 64-bit ones take two), each with whether
/// it is a pointer.
fn params(lines: &[&str]) -> Option<Vec<bool>> {
    let mut text = String::new();
    for line in lines {
        text.push_str(line.split("//").next().unwrap_or(""));
        text.push(' ');
        if line.contains('{') {
            break;
        }
    }
    let open = text.find('(')?;
    let mut depth = 0i32;
    let mut params = Vec::new();
    let mut current = String::new();
    let mut closed = false;
    for c in text[open + 1..].chars() {
        match c {
            ')' if depth == 0 => {
                params.push(std::mem::take(&mut current));
                closed = true;
                break;
            }
            '(' | '<' | '[' => {
                depth += 1;
                current.push(c);
            }
            ')' | '>' | ']' => {
                depth -= 1;
                current.push(c);
            }
            ',' if depth == 0 => params.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    if !closed {
        return None;
    }
    let mut params: Vec<&str> = params
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    if params.first().is_some_and(|p| p.contains("Engine")) {
        params.remove(0);
    }
    let mut words = Vec::new();
    for p in &params {
        let ty = p.split_once(':').map_or(*p, |(_, t)| t).trim();
        if ["f64", "u64", "i64"].contains(&ty) {
            words.extend([false, false]);
        } else if ty.ends_with("ScriptArgs") {
            words.extend([true; 8]);
        } else {
            words.push(ty.starts_with("Ptr") || ty.starts_with('&'));
        }
    }
    Some(words)
}

/// The functions of a file with no address of their own, by name: where their bodies are.
fn helper_fns<'a>(lines: &[&'a str]) -> HashMap<&'a str, (usize, usize)> {
    let mut out = HashMap::new();
    for (k, line) in lines.iter().enumerate() {
        let Some(name) = top_fn_name(line) else {
            continue;
        };
        let mut above = k;
        let mut marked = false;
        while above > 0 {
            above -= 1;
            let l = lines[above].trim_start();
            if l.contains(MARK_NATIVE) || l.contains(MARK_TRANSLATION) {
                marked = true;
                break;
            }
            if !(l.starts_with("//") || l.starts_with("#[")) {
                break;
            }
        }
        if !marked {
            out.insert(name, (k, body_end(lines, k + 1)));
        }
    }
    out
}

/// The line after the body that starts at `from`: the first `}` in column 0.
fn body_end(lines: &[&str], from: usize) -> usize {
    (from..lines.len())
        .find(|&k| lines[k] == "}")
        .map_or(lines.len(), |k| k + 1)
}

/// The name of a function defined at the start of `line`.
fn top_fn_name(line: &str) -> Option<&str> {
    let rest = ["fn ", "pub fn ", "pub(crate) fn ", "pub(super) fn "]
        .iter()
        .find_map(|p| line.strip_prefix(p))?;
    rest.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .next()
        .filter(|n| !n.is_empty())
}

fn address_after(text: &str, marker: &str) -> Option<u32> {
    let rest = text.split_once(marker)?.1.trim_start();
    let rest = rest.strip_prefix("0x").unwrap_or(rest);
    u32::from_str_radix(rest.get(..8)?, 16).ok()
}

/// The integer constants a file defines: `const NAME: u32 = 0x011d_ea3c;`.
fn constants(text: &str) -> BTreeMap<String, u32> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim_start();
        let Some(at) = line.find("const ") else {
            continue;
        };
        if !(at == 0 || line.starts_with("pub")) {
            continue;
        }
        let rest = &line[at + 6..];
        let Some((name, rest)) = rest.split_once(':') else {
            continue;
        };
        let Some((_, value)) = rest.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_end_matches(';').trim();
        if let Some(v) = literal(value) {
            out.insert(name.trim().to_string(), v);
        }
    }
    out
}

/// Tokens, each with whether it is compared with.
type Tokens<T> = Vec<(T, bool)>;

/// The identifiers and integer literals of a line of code, its comment left out.
fn tokens(line: &str) -> (Tokens<&str>, Tokens<u32>) {
    let code = line.split("//").next().unwrap_or("");
    let bytes = code.as_bytes();
    let mut names = Vec::new();
    let mut numbers = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_alphanumeric() || c == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let token = &code[start..i];
            let float =
                bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
            let compared = is_compared(code, start, i);
            if c.is_ascii_digit() {
                if !float {
                    numbers.extend(literal(token).map(|v| (v, compared)));
                }
            } else {
                names.push((token, compared));
            }
        } else {
            i += 1;
        }
    }
    (names, numbers)
}

/// Whether the token from `start` to `end` of `code` is compared with: after a comparison or a range's `..`, or before
/// a match arm's `=>`, a pattern's `|` or a `..`.
fn is_compared(code: &str, start: usize, end: usize) -> bool {
    let before = code[..start].trim_end();
    let after = code[end..].trim_start();
    ["==", "!=", "<=", ">=", "<", ">", ".."]
        .iter()
        .any(|op| before.ends_with(op))
        || ["=>", "|", ".."].iter().any(|op| after.starts_with(op))
}

/// A Rust integer literal's value: `0x0045_cd60`, `0x17u32`, `200`, `1_000i32`.
fn literal(token: &str) -> Option<u32> {
    let clean: String = token.chars().filter(|c| *c != '_').collect();
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        let end = hex
            .find(|c: char| !c.is_ascii_hexdigit())
            .unwrap_or(hex.len());
        let rest = &hex[end..];
        if !(rest.is_empty() || rest.starts_with('u') || rest.starts_with('i')) {
            return None;
        }
        return u64::from_str_radix(&hex[..end], 16).ok().map(|v| v as u32);
    }
    let end = clean
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(clean.len());
    let rest = &clean[end..];
    if !(rest.is_empty() || rest.starts_with('u') || rest.starts_with('i')) {
        return None;
    }
    clean[..end].parse::<u64>().ok().map(|v| v as u32)
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}
