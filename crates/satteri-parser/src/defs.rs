use crate::Span;

#[derive(Clone, Debug)]
pub(crate) struct Definition {
    pub start: u32,
    pub end: u32,
    pub label: Span,
    pub destination: Span,
    pub title: Option<Span>,
}

#[derive(Default)]
pub(crate) struct Definitions {
    pub links: Vec<Definition>,
}

/// Returns how many whole leading lines of the paragraph the definitions consumed.
pub(crate) fn take_definitions(
    _source: &str,
    _lines: &[Span],
    _definitions: &mut Definitions,
    _out: &mut Vec<Definition>,
) -> usize {
    0
}
