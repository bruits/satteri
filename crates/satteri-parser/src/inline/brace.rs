use super::scan::is_ascii_punctuation;
use super::{Inlines, K};

impl Inlines {
    /// The span runs to the `}` balancing the `{` at `pos`, counting every brace a backslash does not escape.
    #[inline(never)]
    pub(super) fn brace_span(&mut self, bytes: &[u8], pos: usize) -> usize {
        if self.unclosed_braces.binary_search(&(pos as u32)).is_ok() {
            return pos + 1;
        }
        let Some(close) = self.closing_brace(bytes, pos) else {
            return pos + 1;
        };
        self.literal_value(K::BraceSpan, bytes, (pos, close + 1), (pos + 1, close));
        close + 1
    }

    /// A search reaching the end has matched every brace pair after `open`, so what it leaves open stays so.
    fn closing_brace(&mut self, bytes: &[u8], open: usize) -> Option<usize> {
        self.brace_stack.clear();
        self.brace_stack.push(open as u32);
        let mut i = open + 1;
        while let Some(off) = memchr::memchr3(b'{', b'}', b'\\', &bytes[i..]) {
            let at = i + off;
            i = at + 1;
            match bytes[at] {
                b'{' => self.brace_stack.push(at as u32),
                b'}' => {
                    self.brace_stack.pop();
                    if self.brace_stack.is_empty() {
                        return Some(at);
                    }
                }
                _ => i += usize::from(bytes.get(i).is_some_and(|&b| is_ascii_punctuation(b))),
            }
        }
        std::mem::swap(&mut self.unclosed_braces, &mut self.brace_stack);
        None
    }
}
