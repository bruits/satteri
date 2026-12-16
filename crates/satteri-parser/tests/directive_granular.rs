use satteri_ast::mdast::MdastNodeType;
use satteri_parser::{Options, parse};

const INPUT: &str = ":::note\nAt 10:30.\n:::\n\n::leaf\n\nA :abbr[HTML].\n";

const CONTAINER: u8 = MdastNodeType::ContainerDirective as u8;
const LEAF: u8 = MdastNodeType::LeafDirective as u8;
const TEXT: u8 = MdastNodeType::TextDirective as u8;

fn node_types(opts: Options) -> Vec<u8> {
    let (arena, _) = parse(INPUT, opts);
    (0..arena.len() as u32)
        .map(|id| arena.get_node(id).node_type)
        .collect()
}

fn directives(opts: Options) -> Vec<u8> {
    node_types(opts)
        .into_iter()
        .filter(|t| [CONTAINER, LEAF, TEXT].contains(t))
        .collect()
}

#[test]
fn umbrella_flag_matches_combined_individual_flags() {
    let individual = Options::ENABLE_CONTAINER_DIRECTIVE
        | Options::ENABLE_LEAF_DIRECTIVE
        | Options::ENABLE_TEXT_DIRECTIVE;
    assert_eq!(
        node_types(Options::ENABLE_DIRECTIVE),
        node_types(individual)
    );
}

#[test]
fn each_flag_parses_only_its_own_form() {
    assert_eq!(directives(Options::ENABLE_CONTAINER_DIRECTIVE), [CONTAINER]);
    assert_eq!(directives(Options::ENABLE_LEAF_DIRECTIVE), [LEAF]);
    assert_eq!(directives(Options::ENABLE_TEXT_DIRECTIVE), [TEXT, TEXT]);
}

#[test]
fn block_directives_without_text_directives() {
    let blocks = Options::ENABLE_CONTAINER_DIRECTIVE | Options::ENABLE_LEAF_DIRECTIVE;
    assert_eq!(directives(blocks), [CONTAINER, LEAF]);
}

fn root_children(input: &str, opts: Options) -> usize {
    parse(input, opts).0.get_children(0).len()
}

#[test]
fn a_disabled_form_does_not_interrupt_a_paragraph() {
    assert_eq!(
        root_children("Para\n::leaf", Options::ENABLE_CONTAINER_DIRECTIVE),
        1
    );
    assert_eq!(
        root_children("Para\n:::note", Options::ENABLE_LEAF_DIRECTIVE),
        1
    );
}
