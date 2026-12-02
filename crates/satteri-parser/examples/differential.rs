mod common;

use std::path::{Path, PathBuf};

const THIRD_PARTY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../satteri-pulldown-cmark/third_party"
);

struct Case {
    name: String,
    source: String,
    extra_options: u32,
    exact: Option<(u32, bool)>,
}

fn commonmark_examples() -> Vec<Case> {
    let json = std::fs::read_to_string(format!("{THIRD_PARTY}/CommonMark/spec.json")).unwrap();
    let examples: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    examples
        .iter()
        .map(|ex| Case {
            name: format!(
                "cm#{} {}",
                ex["example"],
                ex["section"].as_str().unwrap_or("")
            ),
            source: ex["markdown"].as_str().unwrap().to_string(),
            extra_options: 0,
            exact: None,
        })
        .collect()
}

fn gfm_examples() -> Vec<Case> {
    let text = std::fs::read_to_string(format!("{THIRD_PARTY}/GitHub/spec.txt")).unwrap();
    let fence = "````````````````````````````````";
    let mut cases = Vec::new();
    let mut lines = text.lines();
    let mut n = 0;
    while let Some(line) = lines.next() {
        if !line.starts_with(fence) || !line.contains("example") {
            continue;
        }
        n += 1;
        let mut markdown = String::new();
        for body in lines.by_ref() {
            if body == "." {
                break;
            }
            markdown.push_str(body);
            markdown.push('\n');
        }
        for rest in lines.by_ref() {
            if rest.starts_with(fence) {
                break;
            }
        }
        cases.push(Case {
            name: format!("gfm#{n}"),
            source: markdown.replace('→', "\t"),
            extra_options: 0,
            exact: None,
        });
    }
    cases
}

fn jsonl_cases(path: &str) -> Vec<Case> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .filter_map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).ok()?;
            let source = v["md"].as_str()?.to_string();
            let fm = v["fm"].as_bool().unwrap_or(false);
            let exact = v["options"]
                .as_u64()
                .map(|o| (o as u32, v["positions"].as_bool().unwrap_or(false)));
            seen.insert((source.clone(), fm, exact)).then(|| Case {
                name: match exact {
                    Some((o, p)) => format!(
                        "js opts={o}{} {:?}",
                        if p { " pos" } else { "" },
                        source.chars().take(60).collect::<String>()
                    ),
                    None => format!(
                        "js{} {:?}",
                        if fm { "+fm" } else { "" },
                        source.chars().take(60).collect::<String>()
                    ),
                },
                source,
                extra_options: if fm { (1 << 7) | (1 << 8) } else { 0 },
                exact,
            })
        })
        .collect()
}

fn collect_files(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        let mut entries: Vec<_> = std::fs::read_dir(path)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for entry in entries {
            collect_files(&entry, out);
        }
    } else if path.extension().is_some_and(|e| e == "md") {
        out.push(path.to_path_buf());
    }
}

fn file_cases(paths: &[String]) -> Vec<Case> {
    let mut files = Vec::new();
    for p in paths {
        collect_files(Path::new(p), &mut files);
    }
    files
        .into_iter()
        .filter_map(|f| {
            let source = std::fs::read_to_string(&f).ok()?;
            Some(Case {
                name: f.display().to_string(),
                source,
                extra_options: 0,
                exact: None,
            })
        })
        .collect()
}

#[derive(Default)]
struct Tally {
    total: usize,
    tree_same: usize,
    html_same: usize,
    panics: usize,
    old_panics: usize,
    old_panic_cases: Vec<serde_json::Value>,
    failures: Vec<String>,
    mdx: usize,
    errors_same: usize,
    error_failures: Vec<String>,
    failed_cases: Vec<serde_json::Value>,
}

#[allow(clippy::too_many_arguments)]
fn run_suite(
    label: &str,
    cases: &[Case],
    options: u32,
    show: usize,
    keep_positions: bool,
    blocks: bool,
    linecol: bool,
    mask: Option<u32>,
) {
    let keep_positions = keep_positions || linecol;
    let canon = if blocks {
        common::canonical_blocks
    } else {
        common::canonical
    };
    let mut t = Tally::default();
    for case in cases {
        t.total += 1;
        let src = case.source.as_str();
        let (opts, positions) = case
            .exact
            .unwrap_or((options | case.extra_options, linecol));
        if mask.is_some_and(|m| opts & !m != 0) {
            t.total -= 1;
            continue;
        }
        let positions = positions || linecol;
        let keep_positions = keep_positions || positions;
        let new = std::panic::catch_unwind(|| {
            let (doc, errors) = common::new_parse_errors(src, opts, positions);
            (
                common::html(&doc),
                common::readable(&doc),
                canon(doc, keep_positions),
                errors.into_iter().next(),
            )
        });
        let Ok((new_html, new_tree, new_canon, new_error)) = new else {
            t.panics += 1;
            t.failures.push(format!("PANIC {}", case.name));
            continue;
        };
        let old = std::panic::catch_unwind(|| {
            let (doc, errors) = common::old_parse_errors(src, opts, positions);
            (
                common::html(&doc),
                common::readable(&doc),
                canon(doc, keep_positions),
                errors.into_iter().next(),
            )
        });
        let Ok((old_html, old_tree, old_canon, old_error)) = old else {
            t.total -= 1;
            t.old_panics += 1;
            t.old_panic_cases.push(serde_json::json!({
                "md": src,
                "options": opts,
                "positions": positions,
            }));
            continue;
        };
        if opts & (1 << 17) != 0 {
            t.mdx += 1;
            if old_error == new_error {
                t.errors_same += 1;
            } else {
                t.error_failures.push(case.name.clone());
                if t.error_failures.len() <= show {
                    println!("=== error {}", case.name);
                    println!("{}", src.escape_debug());
                    println!("old {old_error:?}\nnew {new_error:?}");
                }
            }
        }
        let tree_same = old_canon == new_canon;
        let html_same = old_html == new_html;
        t.tree_same += tree_same as usize;
        t.html_same += html_same as usize;
        if !tree_same {
            t.failures.push(case.name.clone());
            t.failed_cases.push(serde_json::json!({
                "md": src,
                "options": opts,
                "positions": positions,
                "old_html": old_html,
                "new_html": new_html,
            }));
            if t.failures.len() <= show {
                println!(
                    "=== {} (html {})",
                    case.name,
                    if html_same { "same" } else { "differs" }
                );
                println!("{}", src.escape_debug());
                match old_canon.iter().zip(&new_canon).position(|(a, b)| a != b) {
                    Some(i) => println!(
                        "node #{i}: old {:?}\n         new {:?}",
                        old_canon[i], new_canon[i]
                    ),
                    None => println!(
                        "node counts: old {} new {}",
                        old_canon.len(),
                        new_canon.len()
                    ),
                }
                println!("--- old\n{old_tree}--- new\n{new_tree}");
            }
        }
    }
    println!(
        "{label}: {} cases, tree {}/{} ({:.1}%), html {}/{}, panics {}{}",
        t.total,
        t.tree_same,
        t.total,
        100.0 * t.tree_same as f64 / t.total.max(1) as f64,
        t.html_same,
        t.total,
        t.panics,
        if t.old_panics > 0 {
            format!(", skipped {} old-parser panics", t.old_panics)
        } else {
            String::new()
        }
    );
    if t.mdx > 0 {
        println!(
            "  mdx first error {}/{} ({:.1}%)",
            t.errors_same,
            t.mdx,
            100.0 * t.errors_same as f64 / t.mdx as f64
        );
    }
    if std::env::var_os("LIST").is_some() {
        println!("  failing: {}", t.failures.join(", "));
        println!("  error failing: {}", t.error_failures.join(", "));
    }
    if let Some(path) = std::env::var_os("OLD_PANICS") {
        let lines: String = t.old_panic_cases.iter().map(|c| format!("{c}\n")).collect();
        std::fs::write(path, lines).unwrap();
    }
    if let Some(path) = std::env::var_os("FAILS") {
        let lines: String = t.failed_cases.iter().map(|c| format!("{c}\n")).collect();
        std::fs::write(path, lines).unwrap();
    }
}

fn main() {
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

fn run() {
    let mut suites = Vec::new();
    let mut paths = Vec::new();
    let mut show = 0;
    let mut options = common::GFM;
    let mut keep_positions = false;
    let mut blocks = false;
    let mut linecol = false;
    let mut mask: Option<u32> = None;
    let mut filter: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--cm" => options = common::COMMONMARK,
            "--fm" => options |= (1 << 7) | (1 << 8),
            "--opts" => options |= args.next().unwrap().parse::<u32>().unwrap(),
            "--positions" => keep_positions = true,
            "--blocks" => blocks = true,
            "--linecol" => linecol = true,
            "--mask" => mask = args.next().map(|m| m.parse().unwrap()),
            "--show" => show = args.next().unwrap().parse().unwrap(),
            "--only" => filter = args.next(),
            "spec" | "gfm" => suites.push(arg),
            _ if arg.ends_with(".jsonl") => suites.push(arg),
            _ => paths.push(arg),
        }
    }
    let keep = |cases: Vec<Case>| -> Vec<Case> {
        match &filter {
            Some(f) => cases
                .into_iter()
                .filter(|c| c.name.contains(f.as_str()))
                .collect(),
            None => cases,
        }
    };
    for suite in &suites {
        let cases = keep(if suite == "spec" {
            commonmark_examples()
        } else if suite == "gfm" {
            gfm_examples()
        } else {
            jsonl_cases(suite)
        });
        run_suite(
            suite,
            &cases,
            options,
            show,
            keep_positions,
            blocks,
            linecol,
            mask,
        );
    }
    if !paths.is_empty() {
        run_suite(
            "files",
            &keep(file_cases(&paths)),
            options,
            show,
            keep_positions,
            blocks,
            linecol,
            mask,
        );
    }
}
