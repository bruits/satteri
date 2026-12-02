//! Old and new mdast trees as flat JSON lines, for `oracle.mjs` to compare against remark.

mod common;

use satteri_arena::{Document, Mdast, StringRef};
use satteri_ast::mdast::MdastNodeType;
use serde_json::{Value, json};

fn sref(data: &[u8], at: usize) -> StringRef {
    if data.len() >= at + 8 {
        StringRef::from_bytes(&data[at..at + 8])
    } else {
        StringRef::empty()
    }
}

fn flat(doc: &Document<'_, Mdast>) -> Value {
    let mut out = Vec::new();
    if !doc.is_empty() {
        walk(doc, 0, 0, &mut out);
    }
    Value::Array(out)
}

fn walk(doc: &Document<'_, Mdast>, id: u32, depth: usize, out: &mut Vec<Value>) {
    let node = doc.get_node(id);
    let data = doc.get_type_data(id);
    let name = MdastNodeType::from_u8(node.node_type).map_or("unknown", |t| t.name());
    let s = |at: usize| doc.get_str(sref(data, at)).to_string();
    let opt = |at: usize| Some(s(at)).filter(|v| !v.is_empty());
    let fields = match name {
        "text" | "inlineCode" | "html" | "yaml" | "toml" => json!({ "value": s(0) }),
        "inlineMath" => json!({ "value": s(8) }),
        "code" => json!({ "lang": opt(0), "meta": opt(8), "value": s(16) }),
        "math" => json!({ "meta": opt(0), "value": s(8) }),
        "heading" => json!({ "depth": data.first() }),
        "list" => {
            let ordered = data[4] != 0;
            let start = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            json!({ "ordered": ordered, "start": ordered.then_some(start), "spread": data[5] != 0 })
        }
        "listItem" => {
            let checked = match data[0] {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            };
            json!({ "checked": checked, "spread": data[1] != 0 })
        }
        "link" => json!({ "url": s(0), "title": opt(8) }),
        "image" => json!({ "url": s(0), "alt": s(8), "title": opt(16) }),
        "definition" => {
            json!({ "url": s(0), "title": opt(8), "identifier": s(16), "label": s(24) })
        }
        "footnoteReference" | "footnoteDefinition" => {
            json!({ "identifier": s(0), "label": s(8) })
        }
        "mdxJsxFlowElement" | "mdxJsxTextElement" => {
            let (name, mut attributes) = common::jsx_parts(doc, data);
            attributes.sort();
            json!({ "name": Some(name).filter(|n| !n.is_empty()), "attributes": attributes })
        }
        "mdxFlowExpression" | "mdxTextExpression" | "mdxjsEsm" => json!({ "value": s(0) }),
        "containerDirective" | "leafDirective" | "textDirective" => {
            let count = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
            let mut attributes: Vec<(String, String)> = (0..count)
                .map(|i| (s(16 + i * 16), s(24 + i * 16)))
                .collect();
            attributes.sort();
            json!({ "name": s(0), "attributes": attributes })
        }
        _ => json!({}),
    };
    out.push(json!([
        depth,
        name,
        node.start_offset,
        node.end_offset,
        fields
    ]));
    for &child in doc.get_children(id) {
        walk(doc, child, depth + 1, out);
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
    let path = std::env::args().nth(1).expect("cases.jsonl");
    let text = std::fs::read_to_string(path).unwrap();
    for line in text.lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let src = case["md"].as_str().unwrap();
        let options = case["options"].as_u64().unwrap_or(u64::from(common::GFM)) as u32;
        let run = |parse: fn(&str, u32, bool) -> (Document<'_, Mdast>, common::Errors)| {
            std::panic::catch_unwind(|| {
                let (doc, errors) = parse(src, options, true);
                (flat(&doc), errors.first().map(|e| e.0))
            })
            .unwrap_or((Value::Null, None))
        };
        let (old, old_error) = run(common::old_parse_errors);
        let (new, new_error) = run(common::new_parse_errors);
        println!(
            "{}",
            json!({ "old": old, "new": new, "old_error": old_error, "new_error": new_error })
        );
    }
}
