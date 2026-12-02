mod common;

use std::hint::black_box;
use std::time::Instant;

use satteri_arena::{Document, Mdast};

type ParseFn = for<'a> fn(&'a str, u32, Option<Document<'static, Mdast>>) -> Document<'a, Mdast>;

fn new_parse<'a>(src: &'a str, o: u32, s: Option<Document<'static, Mdast>>) -> Document<'a, Mdast> {
    satteri_parser::parse(src, o, s)
}

fn run(parse: ParseFn, src: &str, options: u32, html: bool, iters: usize) {
    let mut storage = None;
    for _ in 0..iters {
        let doc = parse(src, options, storage.take());
        if html {
            black_box(common::html(&doc));
        } else {
            black_box(&doc);
        }
        storage = Some(doc.into_reusable());
    }
}

fn median_ns(parse: ParseFn, src: &str, options: u32, html: bool) -> f64 {
    let mut batch = 1;
    let warm = Instant::now();
    while warm.elapsed().as_millis() < 200 {
        let t = Instant::now();
        run(parse, src, options, html, batch);
        if t.elapsed().as_micros() < 5000 {
            batch *= 2;
        }
    }
    let mut samples = Vec::new();
    let start = Instant::now();
    while start.elapsed().as_millis() < 700 || samples.len() < 15 {
        let t = Instant::now();
        run(parse, src, options, html, batch);
        samples.push(t.elapsed().as_nanos() as f64 / batch as f64);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    samples[samples.len() / 2]
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let base = if args.iter().any(|a| a == "--cm") {
        common::COMMONMARK
    } else {
        common::GFM
    };
    let options = args
        .iter()
        .filter_map(|a| a.strip_prefix("--opts="))
        .fold(base, |o, n| o | n.parse::<u32>().unwrap());
    let html = args.iter().any(|a| a == "--html");
    let rest: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    if rest.first().map(|s| s.as_str()) == Some("loop") {
        let parse: ParseFn = if rest[1] == "old" {
            common::old_parse_reusing
        } else {
            new_parse
        };
        let src = std::fs::read_to_string(rest[2]).unwrap();
        let iters: usize = rest[3].parse().unwrap();
        if args.iter().any(|a| a == "--pos") {
            for _ in 0..iters {
                black_box(if rest[1] == "old" {
                    common::old_parse_positions(&src, options)
                } else {
                    common::new_parse_positions(&src, options)
                });
            }
            return;
        }
        run(parse, &src, options, html, iters);
        return;
    }
    println!(
        "{:<40} {:>10} {:>10} {:>7}",
        "file", "old us", "new us", "old/new"
    );
    for path in rest {
        let src = std::fs::read_to_string(path).unwrap();
        let old = median_ns(common::old_parse_reusing, &src, options, html) / 1e3;
        let new = median_ns(new_parse, &src, options, html) / 1e3;
        let name = path.rsplit('/').next().unwrap();
        println!("{name:<40} {old:>10.1} {new:>10.1} {:>6.2}x", old / new);
    }
}
