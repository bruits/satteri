mod common;

use std::io::Read;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut options = common::GFM;
    let mut input = None;
    let mut positions = false;
    for arg in args.by_ref() {
        match arg.as_str() {
            "--cm" => options = common::COMMONMARK,
            "--fm" => options |= (1 << 7) | (1 << 8),
            "--pos" => positions = true,
            _ if arg.starts_with("--opts=") => options |= arg[7..].parse::<u32>().unwrap(),
            _ => {
                input = Some(
                    arg.replace("\\n", "\n")
                        .replace("\\t", "\t")
                        .replace("\\r", "\r"),
                )
            }
        }
    }
    let src = input.unwrap_or_else(|| {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).unwrap();
        s
    });
    let (old, old_errors) = common::old_parse_errors(&src, options, positions);
    let (new, new_errors) = common::new_parse_errors(&src, options, positions);
    println!("--- old\n{}{}", common::readable(&old), common::html(&old));
    for e in &old_errors {
        println!("error {e:?}");
    }
    println!("--- new\n{}{}", common::readable(&new), common::html(&new));
    for e in &new_errors {
        println!("error {e:?}");
    }
}
