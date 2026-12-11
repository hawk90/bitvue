//! Lists duplicate logic in library code.
//!
//! Ported from revue's `tools/dupfind` (hawk90/revue#1833). Changes for bitvue:
//! several roots or `--workspace` (every `crates/*/src` except the vendored
//! and test-only crates), paths relative to the repo root, files pulled in by
//! `#[cfg(test)] mod x;` (also with `#[path]`) skipped, `cfg(not(test))` kept,
//! the `arch` tag for SIMD variants, and `match` tables and table files
//! tagged `data`.
//!
//! Every function body is parsed with `syn` and turned into a token list in
//! which identifiers and literals are each one token, and keywords and
//! punctuation are kept. Renamed copies therefore match. Test code
//! (`#[test]`, `#[cfg(test)]`, `tests.rs`, `*_test.rs`, `*_tests.rs`,
//! `tests/`, `benches/`) is left out: test functions look alike by design.
//!
//! Three kinds of candidates are printed:
//! - whole functions with the same token list;
//! - near-miss functions: the Jaccard similarity of their token 8-grams;
//! - shared blocks: a run of tokens found in two functions, or twice in one.
//!
//! Each candidate is tagged:
//! - `data`: no `let`, `if`, loop, `?` or method call other than on a
//!   literal (tables, presets, `match` arms to literals), a function whose
//!   body is one `match` with no control flow (enum conversion tables), or a
//!   function in a table file such as `defaults.rs`;
//! - `arch`: the two sides are the same operation for different SIMD
//!   architectures (`avx2` / `neon` / `sse2` / `scalar`, by file, function
//!   name suffix or `#[target_feature]`), same shape by design;
//! - `logic`: the rest.
//!
//! ```text
//! cargo run --release --manifest-path tools/dupfind/Cargo.toml -- --workspace
//! cargo run --release --manifest-path tools/dupfind/Cargo.toml -- crates/bitvue-avc/src
//!     [--root DIR] [--whole 40] [--near-tokens 60] [--near 0.7] [--block 60]
//! ```
//! These are candidates for a reader, not findings.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use syn::visit::Visit;

/// Crates `--workspace` leaves out: vendored code and test-only crates
const EXCLUDED_CRATES: &[&str] = &["vendor", "bitvue-benchmarks", "bitvue-test-alloc"];

/// File names whose functions are tables by construction
const DATA_FILES: &[&str] = &["defaults.rs", "tables.rs"];

/// SIMD architecture names, as file stems or function name suffixes
const ARCHES: &[&str] = &[
    "avx512", "avx2", "avx", "sse41", "sse4", "ssse3", "sse2", "sse", "neon", "wasm", "simd128",
    "scalar",
];

/// One function body.
struct Func {
    file: String,
    name: String,
    start: usize,
    end: usize,
    tokens: Vec<&'static str>,
    /// The source line of each token
    lines: Vec<usize>,
    /// The SIMD architecture this function is written for, if any
    arch: Option<&'static str>,
    /// In a table file, or a body that is one `match` mapping each arm to a
    /// value: always `data`
    table: bool,
}

impl Func {
    fn at(&self) -> String {
        format!("{}:{}-{} {}", self.file, self.start, self.end, self.name)
    }

    fn block_at(&self, from: usize, len: usize) -> String {
        let (a, b) = (self.lines[from], self.lines[from + len - 1]);
        format!("{}:{}-{} {}", self.file, a, b, self.name)
    }
}

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "false",
    "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe",
    "use", "where", "while", "Some", "None", "Ok", "Err",
];
const PUNCT: &[&str] = &[
    "!", "#", "$", "%", "&", "'", "*", "+", ",", "-", ".", "/", ":", ";", "<", "=", ">", "?", "@",
    "^", "|", "~",
];

fn is_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        if a.path().is_ident("test") {
            return true;
        }
        a.path().is_ident("cfg")
            && a.meta
                .to_token_stream()
                .into_iter()
                .any(|t| mentions_test(&t))
    })
}

/// `test` anywhere in a `cfg`, except under `not(..)`: `cfg(not(test))` is
/// library code
fn mentions_test(t: &TokenTree) -> bool {
    match t {
        TokenTree::Ident(i) => i == "test",
        TokenTree::Group(g) => {
            let mut not = false;
            g.stream().into_iter().any(|t| {
                let skip = not && matches!(&t, TokenTree::Group(_));
                not = matches!(&t, TokenTree::Ident(i) if i == "not");
                !skip && !not && mentions_test(&t)
            })
        }
        _ => false,
    }
}

/// The architecture a `#[target_feature(enable = "..")]` names
fn target_feature(attrs: &[syn::Attribute]) -> Option<&'static str> {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("target_feature"))
        .find_map(|a| arch_in(&a.meta.to_token_stream().to_string()))
}

fn arch_in(text: &str) -> Option<&'static str> {
    let text = text.to_ascii_lowercase().replace('.', "");
    ARCHES.iter().copied().find(|arch| text.contains(arch))
}

/// The architecture a file stem or function name ends with
fn arch_suffix(name: &str) -> Option<&'static str> {
    ARCHES
        .iter()
        .copied()
        .find(|arch| name == *arch || name.ends_with(&format!("_{arch}")))
}

fn normalize(ts: TokenStream, tokens: &mut Vec<&'static str>, lines: &mut Vec<usize>) {
    for t in ts {
        let line = t.span().start().line;
        match t {
            TokenTree::Ident(i) => {
                let s = i.to_string();
                tokens.push(KEYWORDS.iter().find(|k| **k == s).copied().unwrap_or("I"));
            }
            TokenTree::Literal(_) => tokens.push("L"),
            TokenTree::Punct(p) => {
                let c = p.as_char().to_string();
                tokens.push(PUNCT.iter().find(|k| **k == c).copied().unwrap_or("P"));
            }
            TokenTree::Group(g) => {
                let (open, close) = match g.delimiter() {
                    Delimiter::Brace => ("{", "}"),
                    Delimiter::Bracket => ("[", "]"),
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::None => ("", ""),
                };
                tokens.push(open);
                lines.push(line);
                normalize(g.stream(), tokens, lines);
                tokens.push(close);
                lines.push(g.span_close().start().line);
                continue;
            }
        }
        lines.push(line);
    }
}

struct Collect<'a> {
    file: &'a str,
    funcs: &'a mut Vec<Func>,
    self_ty: String,
    /// From the file name
    file_arch: Option<&'static str>,
    table: bool,
}

impl Collect<'_> {
    fn push(
        &mut self,
        name: String,
        attrs: &[syn::Attribute],
        sig: &syn::Signature,
        block: &syn::Block,
    ) {
        let (mut tokens, mut lines) = (Vec::new(), Vec::new());
        normalize(block.to_token_stream(), &mut tokens, &mut lines);
        let arch = target_feature(attrs)
            .or_else(|| arch_suffix(&sig.ident.to_string()))
            .or(self.file_arch);
        self.funcs.push(Func {
            file: self.file.to_string(),
            name,
            start: sig.fn_token.span.start().line,
            end: block.brace_token.span.close().end().line,
            table: self.table || is_match_table(&tokens),
            tokens,
            lines,
            arch,
        });
    }
}

impl<'ast> Visit<'ast> for Collect<'_> {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if !is_test(&m.attrs) {
            syn::visit::visit_item_mod(self, m);
        }
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        if !is_test(&f.attrs) {
            self.push(f.sig.ident.to_string(), &f.attrs, &f.sig, &f.block);
        }
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        if is_test(&i.attrs) {
            return;
        }
        let ty = i.self_ty.to_token_stream().to_string().replace(' ', "");
        let outer = std::mem::replace(&mut self.self_ty, ty);
        syn::visit::visit_item_impl(self, i);
        self.self_ty = outer;
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if !is_test(&f.attrs) {
            let name = format!("{}::{}", self.self_ty, f.sig.ident);
            self.push(name, &f.attrs, &f.sig, &f.block);
        }
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        if let (Some(block), false) = (&f.default, is_test(&f.attrs)) {
            self.push(f.sig.ident.to_string(), &f.attrs, &f.sig, block);
        }
    }
}

/// Finds the files that `#[cfg(test)] mod x;` declarations pull in.
struct TestMods<'a> {
    /// The directory child modules of the current scope live in
    dir: PathBuf,
    /// The directory `#[path]` is relative to
    file_dir: &'a Path,
    found: &'a mut Vec<PathBuf>,
}

impl<'ast> Visit<'ast> for TestMods<'_> {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        let name = m.ident.to_string();
        if m.content.is_some() {
            if !is_test(&m.attrs) {
                let inner = self.dir.join(&name);
                let outer = std::mem::replace(&mut self.dir, inner);
                syn::visit::visit_item_mod(self, m);
                self.dir = outer;
            }
            return;
        }
        if !is_test(&m.attrs) {
            return;
        }
        let path = m.attrs.iter().find_map(|a| match &a.meta {
            syn::Meta::NameValue(nv) if nv.path.is_ident("path") => match &nv.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) => Some(s.value()),
                _ => None,
            },
            _ => None,
        });
        match path {
            Some(p) => self.found.push(self.file_dir.join(p)),
            None => {
                self.found.push(self.dir.join(format!("{name}.rs")));
                self.found.push(self.dir.join(&name));
            }
        }
    }
}

fn is_test_file(path: &str) -> bool {
    path.ends_with("/tests.rs")
        || path.ends_with("_tests.rs")
        || path.ends_with("_test.rs")
        || path.contains("/tests/")
        || path.contains("/benches/")
}

struct Options {
    root: Option<PathBuf>,
    roots: Vec<PathBuf>,
    workspace: bool,
    whole: usize,
    near_tokens: usize,
    near: f64,
    block: usize,
}

fn options() -> Options {
    let mut o = Options {
        root: None,
        roots: Vec::new(),
        workspace: false,
        whole: 40,
        near_tokens: 60,
        near: 0.7,
        block: 60,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().expect("a value after the option");
        match a.as_str() {
            "--root" => o.root = Some(value().into()),
            "--workspace" => o.workspace = true,
            "--whole" => o.whole = value().parse().expect("--whole N"),
            "--near-tokens" => o.near_tokens = value().parse().expect("--near-tokens N"),
            "--near" => o.near = value().parse().expect("--near 0.0..1.0"),
            "--block" => o.block = value().parse().expect("--block N"),
            _ => o.roots.push(a.into()),
        }
    }
    o
}

/// The nearest directory, from the current one up, with `Cargo.toml` and `crates/`
fn find_root() -> PathBuf {
    let cwd = std::env::current_dir().expect("a current directory");
    cwd.ancestors()
        .find(|d| d.join("Cargo.toml").is_file() && d.join("crates").is_dir())
        .unwrap_or(&cwd)
        .to_path_buf()
}

/// Every `crates/*/src` except [`EXCLUDED_CRATES`]
fn workspace_roots(root: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = std::fs::read_dir(root.join("crates"))
        .expect("a crates/ directory under the root")
        .map(|e| e.expect("a readable directory").path())
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            !EXCLUDED_CRATES.contains(&name.as_ref()) && p.join("src").is_dir()
        })
        .map(|p| p.join("src"))
        .collect();
    roots.sort();
    roots
}

fn relative(path: &Path, root: &Path) -> String {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    path.strip_prefix(root)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn collect(roots: &[PathBuf], root: &Path) -> Vec<Func> {
    let mut files = Vec::new();
    let mut test_paths = Vec::new();
    for dir in roots {
        for entry in walkdir::WalkDir::new(dir).sort_by_file_name() {
            let entry = entry.expect("a readable directory");
            let path = relative(entry.path(), root);
            if !path.ends_with(".rs") || is_test_file(&path) {
                continue;
            }
            let source = std::fs::read_to_string(entry.path()).expect("a readable file");
            let file = syn::parse_file(&source).unwrap_or_else(|e| panic!("{path}: {e}"));
            let fs_path = entry.path().canonicalize().expect("a file that exists");
            let file_dir = fs_path.parent().expect("a file in a directory");
            let stem = fs_path.file_stem().unwrap_or_default().to_string_lossy();
            // Child modules of `mod.rs`, `lib.rs` and `main.rs` sit beside them
            let dir = match stem.as_ref() {
                "mod" | "lib" | "main" => file_dir.to_path_buf(),
                _ => file_dir.join(stem.as_ref()),
            };
            TestMods {
                dir,
                file_dir,
                found: &mut test_paths,
            }
            .visit_file(&file);
            files.push((fs_path, path, file));
        }
    }
    let mut funcs = Vec::new();
    for (fs_path, path, file) in &files {
        if test_paths.iter().any(|t| fs_path.starts_with(t)) {
            continue;
        }
        let stem = fs_path.file_stem().unwrap_or_default().to_string_lossy();
        let name = fs_path.file_name().unwrap_or_default().to_string_lossy();
        Collect {
            file: path,
            funcs: &mut funcs,
            self_ty: String::new(),
            file_arch: arch_suffix(&stem),
            table: DATA_FILES.contains(&name.as_ref()),
        }
        .visit_file(file);
    }
    funcs
}

fn is_control(t: &str) -> bool {
    matches!(t, "let" | "if" | "for" | "while" | "loop" | "?")
}

/// A body that is a single `match` with no control flow in its arms, such as
/// an enum-to-name table (`Self::A => "a".to_string()`): same shape on purpose
fn is_match_table(tokens: &[&str]) -> bool {
    if tokens.get(1) != Some(&"match") || tokens.iter().any(|t| is_control(t)) {
        return false;
    }
    // The arms' group must close right before the body does
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(2) {
        match *t {
            "(" | "[" => depth += 1,
            ")" | "]" => depth = depth.saturating_sub(1),
            "{" if depth == 0 => {
                let mut level = 0usize;
                for (j, t) in tokens.iter().enumerate().skip(i) {
                    match *t {
                        "{" => level += 1,
                        "}" => {
                            level -= 1;
                            if level == 0 {
                                return tokens[j + 1..] == ["}"];
                            }
                        }
                        _ => {}
                    }
                }
                return false;
            }
            _ => {}
        }
    }
    false
}

fn kind(tokens: &[&str]) -> &'static str {
    let control = tokens.iter().any(|t| is_control(t));
    // A method on a literal (`"a".to_string()`) is a value, not logic
    let method_call = tokens
        .windows(4)
        .any(|w| w[1..] == [".", "I", "("] && w[0] != "L");
    if control || method_call {
        "logic"
    } else {
        "data"
    }
}

/// The tag of a candidate over `members`, whose matched tokens are `tokens`
fn tag(funcs: &[Func], members: &[usize], tokens: &[&str]) -> &'static str {
    if members.iter().all(|&i| funcs[i].table) {
        return "data";
    }
    let arches: HashSet<_> = members.iter().map(|&i| funcs[i].arch).collect();
    if arches.len() > 1 && !arches.contains(&None) {
        return "arch";
    }
    kind(tokens)
}

fn hash<T: Hash + ?Sized>(t: &T) -> u64 {
    let mut h = DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

/// Groups of functions with the same token list. Returns the pairs they cover.
fn whole(funcs: &[Func], min: usize) -> HashSet<(usize, usize)> {
    let mut groups: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, f) in funcs
        .iter()
        .enumerate()
        .filter(|(_, f)| f.tokens.len() >= min)
    {
        groups.entry(hash(&f.tokens)).or_default().push(i);
    }
    let mut groups: Vec<_> = groups.into_values().filter(|g| g.len() > 1).collect();
    groups.sort_by_key(|g| (std::cmp::Reverse(funcs[g[0]].tokens.len() * g.len()), g[0]));
    println!(
        "# WHOLE: same normalized body, at least {min} tokens: {} groups",
        groups.len()
    );
    let mut pairs = HashSet::new();
    for g in &groups {
        let f = &funcs[g[0]];
        println!(
            "## [{}] {} copies, {} tokens",
            tag(funcs, g, &f.tokens),
            g.len(),
            f.tokens.len()
        );
        for &i in g {
            println!("- {}", funcs[i].at());
        }
        for (x, &a) in g.iter().enumerate() {
            for &b in &g[x + 1..] {
                pairs.insert((a, b));
            }
        }
    }
    pairs
}

fn near(funcs: &[Func], min: usize, threshold: f64, skip: &HashSet<(usize, usize)>) {
    const K: usize = 8;
    let grams: Vec<HashSet<u64>> = funcs
        .iter()
        .map(|f| match f.tokens.len() >= min {
            true => f.tokens.windows(K).map(hash).collect(),
            false => HashSet::new(),
        })
        .collect();
    let mut index: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, set) in grams.iter().enumerate() {
        for &g in set {
            index.entry(g).or_default().push(i);
        }
    }
    let mut shared: HashMap<(usize, usize), usize> = HashMap::new();
    // An 8-gram in very many functions is boilerplate and says nothing
    for ids in index.values().filter(|ids| ids.len() <= 60) {
        for (x, &a) in ids.iter().enumerate() {
            for &b in &ids[x + 1..] {
                *shared.entry((a, b)).or_default() += 1;
            }
        }
    }
    let mut found: Vec<_> = shared
        .into_iter()
        .filter(|(pair, _)| !skip.contains(pair))
        .map(|((a, b), n)| {
            (
                n as f64 / (grams[a].len() + grams[b].len() - n) as f64,
                a,
                b,
            )
        })
        .filter(|(j, _, _)| *j >= threshold)
        .collect();
    found.sort_by(|x, y| y.0.total_cmp(&x.0).then((x.1, x.2).cmp(&(y.1, y.2))));
    println!();
    println!(
        "# NEAR: token {K}-gram Jaccard at least {threshold}, at least {min} tokens: {} pairs",
        found.len()
    );
    for (j, a, b) in found {
        let (x, y) = (&funcs[a], &funcs[b]);
        let tag = tag(funcs, &[a, b], &x.tokens);
        println!("- [{tag}] {j:.2} {} <> {}", x.at(), y.at());
    }
}

/// Runs of at least `min` tokens found in two functions, or twice in one.
/// Only the longest run of each pair of functions is printed.
fn blocks(funcs: &[Func], min: usize, skip: &HashSet<(usize, usize)>) {
    // (window hash, function, offset), sorted: far less memory than a map of
    // vectors on a large tree
    let mut windows: Vec<(u64, u32, u32)> = Vec::new();
    for (i, f) in funcs.iter().enumerate() {
        for (at, window) in f.tokens.windows(min).enumerate() {
            windows.push((hash(window), i as u32, at as u32));
        }
    }
    windows.sort_unstable();
    let mut hits: HashMap<(usize, usize), Vec<(usize, usize)>> = HashMap::new();
    for occ in windows.chunk_by(|p, q| p.0 == q.0) {
        if !(2..=12).contains(&occ.len()) {
            continue;
        }
        for (x, a) in occ.iter().enumerate() {
            for b in &occ[x + 1..] {
                let (a, b) = ((a.1 as usize, a.2 as usize), (b.1 as usize, b.2 as usize));
                let (a, b) = if a <= b { (a, b) } else { (b, a) };
                // Inside one function, the two copies must not overlap
                if a.0 == b.0 && b.1 < a.1 + min {
                    continue;
                }
                hits.entry((a.0, b.0)).or_default().push((a.1, b.1));
            }
        }
    }
    let mut found = Vec::new();
    for ((a, b), mut at) in hits {
        if skip.contains(&(a, b)) {
            continue;
        }
        at.sort_unstable();
        // Consecutive windows on the same diagonal make one run
        let mut runs: Vec<(usize, usize, usize)> = Vec::new();
        for (x, y) in at {
            match runs.last_mut() {
                Some(r) if x == r.0 + r.2 && y == r.1 + r.2 => r.2 += 1,
                _ => runs.push((x, y, 1)),
            }
        }
        let (x, y, n) = runs
            .into_iter()
            .max_by_key(|r| (r.2, std::cmp::Reverse((r.0, r.1))))
            .expect("a pair with a hit has a run");
        let len = n + min - 1;
        let (fa, fb) = (&funcs[a], &funcs[b]);
        found.push((
            len,
            tag(funcs, &[a, b], &fa.tokens[x..x + len]),
            fa.block_at(x, len),
            fb.block_at(y, len),
        ));
    }
    found.sort_by(|p, q| {
        q.0.cmp(&p.0)
            .then_with(|| p.2.cmp(&q.2))
            .then_with(|| p.3.cmp(&q.3))
    });
    println!();
    println!(
        "# BLOCK: a run of at least {min} tokens in two functions or twice in one: {} pairs",
        found.len()
    );
    for (len, kind, a, b) in found {
        println!("- [{kind}] {len} tokens: {a} <> {b}");
    }
}

fn main() {
    let o = options();
    let root = o.root.clone().unwrap_or_else(find_root);
    let root = root.canonicalize().expect("a root directory that exists");
    let mut roots = o.roots.clone();
    if o.workspace {
        roots.extend(workspace_roots(&root));
    }
    if roots.is_empty() {
        roots.push("src".into());
    }
    let funcs = collect(&roots, &root);
    eprintln!("{} functions", funcs.len());
    let same = whole(&funcs, o.whole);
    near(&funcs, o.near_tokens, o.near, &same);
    blocks(&funcs, o.block, &same);
}
