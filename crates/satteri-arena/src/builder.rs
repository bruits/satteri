use crate::line_index::scan_lines;
use crate::{ArenaKind, ArenaNode, Document, NodePosition, StringRef, TypeDataWriter};

/// Builder for an owned arena. Borrowed documents use the same builder and node layout.
pub type ArenaBuilder<K> = DocumentBuilder<'static, K>;

/// Collect children while constructing a tree in depth-first order.
pub struct DocumentBuilder<'a, K: ArenaKind> {
    arena: Document<'a, K>,
    stack: Vec<OpenNode>,
    pending_children: Vec<u32>,
    /// Byte offset where each source line starts, built on first use by
    /// [`Self::source_offset_at`]; empty until then.
    line_starts: Vec<u32>,
    line_is_ascii: Vec<bool>,
    /// Where the last non-ASCII lookup landed; plugins hand positions back in document order.
    column_cursor: ColumnCursor,
    /// A character start about every 64 bytes with its UTF-16 offset, built on the first far lookup.
    checkpoints: Vec<(u32, u32)>,
}

#[derive(Clone, Copy, Default)]
struct ColumnCursor {
    line: u32,
    units: u32,
    offset: u32,
}

const FAR: u32 = 256;

// Each open node owns a suffix of pending_children. Closing it moves that
// suffix into the arena and appends its ID to its parent's pending children.
struct OpenNode {
    id: u32,
    children_start: u32,
}

impl<'a, K: ArenaKind> DocumentBuilder<'a, K> {
    pub fn new(source: String) -> Self {
        Self::from_arena(Document::new(source))
    }

    pub fn add_leaf(&mut self, node_type: u8) -> u32 {
        self.add_leaf_with_position(node_type, NodePosition::default(), &[])
    }

    pub fn begin_data_current(&mut self) -> TypeDataWriter {
        self.arena.begin_type_data(self.current_node_id())
    }

    pub fn finish_data_current(&mut self, writer: TypeDataWriter) {
        self.arena.finish_type_data(writer);
    }

    pub fn from_arena(arena: Document<'a, K>) -> Self {
        Self {
            pending_children: Vec::with_capacity(arena.children.capacity()),
            arena,
            stack: Vec::with_capacity(16),
            line_starts: Vec::new(),
            line_is_ascii: Vec::new(),
            column_cursor: ColumnCursor::default(),
            checkpoints: Vec::new(),
        }
    }

    #[inline(always)]
    pub fn open_node(&mut self, node_type: u8) -> u32 {
        let id = self.arena.alloc_node(node_type);
        self.stack.push(OpenNode {
            id,
            children_start: self.pending_children.len() as u32,
        });
        id
    }

    #[inline(always)]
    pub fn open_node_with_position(
        &mut self,
        node_type: u8,
        position: NodePosition,
        data: &[u8],
    ) -> u32 {
        let parent = self.stack.last().map_or(u32::MAX, |node| node.id);
        let id = self.push_leaf(parent, node_type, position, data);
        self.stack.push(OpenNode {
            id,
            children_start: self.pending_children.len() as u32,
        });
        id
    }

    #[inline(always)]
    pub fn close_node(&mut self) -> u32 {
        let OpenNode { id, children_start } = self.stack.pop().expect("open node");
        let start = children_start as usize;
        let count = self.pending_children.len() - start;
        let node = &mut self.arena.nodes[id as usize];
        node.children_start = self.arena.children.len() as u32;
        node.children_count = count as u32;
        self.arena
            .children
            .extend_from_slice(&self.pending_children[start..]);
        self.pending_children.truncate(start);
        if let Some(parent) = self.stack.last() {
            self.arena.nodes[id as usize].parent = parent.id;
            self.pending_children.push(id);
        }
        id
    }

    #[inline(always)]
    pub fn add_leaf_with_position(
        &mut self,
        node_type: u8,
        position: NodePosition,
        data: &[u8],
    ) -> u32 {
        let parent = self.stack.last().map_or(u32::MAX, |node| node.id);
        let id = self.push_leaf(parent, node_type, position, data);
        if parent != u32::MAX {
            self.pending_children.push(id);
        }
        id
    }

    #[inline(always)]
    fn push_leaf(
        &mut self,
        parent: u32,
        node_type: u8,
        position: NodePosition,
        data: &[u8],
    ) -> u32 {
        let node_id = self.arena.nodes.len() as u32;
        let (data_offset, data_len) = if data.is_empty() {
            (0, 0)
        } else {
            let offset = self.arena.type_data.len() as u32;
            self.arena.type_data.extend_from_slice(data);
            self.arena.pad_type_data_tail(data.len());
            (offset, data.len() as u32)
        };
        self.arena.nodes.push(ArenaNode {
            id: node_id,
            node_type,
            _pad: [0; 3],
            parent,
            start_offset: position.start_offset,
            end_offset: position.end_offset,
            start_line: position.start_line,
            start_column: position.start_column,
            end_line: position.end_line,
            end_column: position.end_column,
            children_start: 0,
            children_count: 0,
            data_offset,
            data_len,
        });
        node_id
    }

    #[inline(always)]
    pub fn add_only_child_with_position(
        &mut self,
        parent: u32,
        node_type: u8,
        position: NodePosition,
        data: &[u8],
    ) -> u32 {
        assert_eq!(self.arena.nodes[parent as usize].children_count, 0);
        assert_ne!(self.stack.last().map(|node| node.id), Some(parent));
        let id = self.push_leaf(parent, node_type, position, data);
        let start = self.arena.children.len() as u32;
        self.arena.children.push(id);
        self.arena.nodes[parent as usize].children_start = start;
        self.arena.nodes[parent as usize].children_count = 1;
        id
    }

    /// Byte offset of a 1-based `(line, column)` in the source, the inverse of
    /// [`crate::LineIndex::utf16_offset_at`]: columns count UTF-16 code units.
    /// `None` when the pair is outside the source or splits a character.
    pub fn source_offset_at(&mut self, line: u32, column: u32) -> Option<u32> {
        if self.line_starts.is_empty() {
            self.index_lines();
        }
        let line_index = line.checked_sub(1)? as usize;
        let start = *self.line_starts.get(line_index)?;
        let source = self.arena.source();
        let end = self
            .line_starts
            .get(line_index + 1)
            .map_or(source.len() as u32, |&next| next);
        let target = column.checked_sub(1)?;
        if self.line_is_ascii[line_index] {
            return (target <= end - start).then_some(start + target);
        }
        let cursor = self.column_cursor;
        let (mut units, from) = if cursor.line == line && cursor.units <= target {
            (cursor.units, cursor.offset)
        } else {
            (0, start)
        };
        // Counting from the line start or a distant cursor each time is quadratic on a long line.
        if target - units > FAR {
            return self.offset_from_checkpoint(line, column, start, end);
        }
        for (index, ch) in source[from as usize..end as usize].char_indices() {
            if units == target {
                let offset = from + index as u32;
                self.column_cursor = ColumnCursor {
                    line,
                    units,
                    offset,
                };
                return Some(offset);
            }
            units += ch.len_utf16() as u32;
        }
        (units == target).then_some(end)
    }

    /// Moves the cursor to the last checkpoint before the column, near enough for the lookup to count on from it.
    #[cold]
    #[inline(never)]
    fn offset_from_checkpoint(
        &mut self,
        line: u32,
        column: u32,
        start: u32,
        end: u32,
    ) -> Option<u32> {
        let source = self.arena.source();
        if self.checkpoints.is_empty() {
            let (mut units, mut next) = (0, 0);
            for (i, ch) in source.char_indices() {
                if i >= next {
                    self.checkpoints.push((i as u32, units));
                    next = i + 64;
                }
                units += ch.len_utf16() as u32;
            }
        }
        let (offset, units) =
            self.checkpoints[self.checkpoints.partition_point(|&(o, _)| o <= start) - 1];
        let line_units = units
            + source[offset as usize..start as usize]
                .encode_utf16()
                .count() as u32;
        let goal = line_units + column - 1;
        let (offset, units) =
            self.checkpoints[self.checkpoints.partition_point(|&(_, u)| u <= goal) - 1];
        // A column on the line has a checkpoint after the line start and within FAR units before it.
        if offset <= start || offset > end || goal - units > FAR {
            return None;
        }
        self.column_cursor = ColumnCursor {
            line,
            units: units - line_units,
            offset,
        };
        self.source_offset_at(line, column)
    }

    fn index_lines(&mut self) {
        let (starts, meta) = scan_lines(self.arena.source().as_bytes());
        self.line_is_ascii = if meta.is_empty() {
            vec![true; starts.len()]
        } else {
            meta.iter().map(|line| line.is_ascii).collect()
        };
        self.line_starts = starts;
    }

    #[inline(always)]
    pub fn set_position_current(&mut self, position: NodePosition) {
        let id = self.current_node_id();
        self.arena.set_position(id, position);
    }

    #[inline(always)]
    pub fn set_data_current(&mut self, data: &[u8]) {
        let id = self.current_node_id();
        self.arena.set_type_data(id, data);
    }

    pub fn alloc_string(&mut self, text: &str) -> StringRef {
        self.arena.alloc_string(text)
    }

    #[inline(always)]
    pub fn current_node_id(&self) -> u32 {
        self.stack.last().expect("open node").id
    }

    pub fn stack_depth(&self) -> usize {
        self.stack.len()
    }

    pub fn stack_node_id(&self, depth: usize) -> Option<u32> {
        self.stack.get(depth).map(|node| node.id)
    }

    #[inline(always)]
    pub fn last_sibling_id(&self) -> Option<u32> {
        self.current_pending_children().last().copied()
    }

    pub fn current_pending_children(&self) -> &[u32] {
        let start = self
            .stack
            .last()
            .map_or(0, |node| node.children_start as usize);
        &self.pending_children[start..]
    }

    pub fn sort_current_pending_children_by_source_order(&mut self) {
        let start = self
            .stack
            .last()
            .map_or(0, |node| node.children_start as usize);
        let arena = &self.arena;
        self.pending_children[start..].sort_by_key(|&id| {
            let node = arena.get_node(id);
            (node.end_offset, node.start_offset)
        });
    }

    pub fn update_leaf(&mut self, id: u32, position: NodePosition, data: &[u8]) {
        self.arena.set_position(id, position);
        self.arena.set_type_data(id, data);
    }

    pub fn arena_ref(&self) -> &Document<'a, K> {
        &self.arena
    }

    pub fn arena_mut(&mut self) -> &mut Document<'a, K> {
        &mut self.arena
    }

    pub fn finish(mut self) -> Document<'a, K> {
        while !self.stack.is_empty() {
            self.close_node();
        }
        self.arena
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mdast;

    #[test]
    fn simple_open_close() {
        let mut builder: ArenaBuilder<Mdast> = ArenaBuilder::new("# Hello".to_string());
        let root = builder.open_node(0);
        let heading = builder.open_node(2);
        let text = builder.add_leaf(10);
        let heading_closed = builder.close_node();
        let root_closed = builder.close_node();
        assert_eq!(heading_closed, heading);
        assert_eq!(root_closed, root);

        let arena = builder.finish();
        assert_eq!(arena.len(), 3);
        assert_eq!(arena.get_children(root), &[heading]);
        assert_eq!(arena.get_children(heading), &[text]);
        assert_eq!(arena.get_node(text).parent, heading);
        assert_eq!(arena.get_node(heading).parent, root);
    }

    #[test]
    fn finish_closes_open_nodes() {
        let mut builder: ArenaBuilder<Mdast> = ArenaBuilder::new(String::new());
        builder.open_node(0);
        builder.open_node(1);
        builder.add_leaf(10);
        // Do NOT close explicitly. finish() should handle it.
        let arena = builder.finish();
        assert_eq!(arena.len(), 3);
    }

    #[test]
    fn leaf_has_no_children() {
        let mut builder: ArenaBuilder<Mdast> = ArenaBuilder::new(String::new());
        builder.open_node(0);
        let leaf = builder.add_leaf(14);
        builder.close_node();
        let arena = builder.finish();
        assert_eq!(arena.get_children(leaf), &[] as &[u32]);
    }

    #[test]
    fn position_and_data_current() {
        let mut builder: ArenaBuilder<Mdast> = ArenaBuilder::new("hello".to_string());
        let id = builder.open_node(10);
        builder.set_position_current(NodePosition {
            start_offset: 0,
            end_offset: 5,
            start_line: 1,
            start_column: 1,
            end_line: 1,
            end_column: 6,
        });
        builder.set_data_current(&[42u8]);
        builder.close_node();
        let arena = builder.finish();
        let node = arena.get_node(id);
        assert_eq!(node.start_offset, 0);
        assert_eq!(node.end_offset, 5);
        assert_eq!(node.data_len, 1);
    }

    #[test]
    fn source_offset_at_counts_columns_in_utf16_units() {
        // "é" is 2 bytes and 1 unit; "😀" is 4 bytes and 2 units.
        let mut builder: ArenaBuilder<Mdast> = ArenaBuilder::new("# T😀tle\r\n\né😀 b".to_string());
        assert_eq!(builder.source_offset_at(1, 1), Some(0));
        assert_eq!(builder.source_offset_at(1, 4), Some(3)); // the 😀
        assert_eq!(builder.source_offset_at(1, 6), Some(7)); // the `t` after it
        assert_eq!(builder.source_offset_at(1, 9), Some(10)); // end of the line's text
        assert_eq!(builder.source_offset_at(3, 1), Some(13)); // after the CRLF and the LF
        assert_eq!(builder.source_offset_at(3, 4), Some(19)); // the space after é😀
        assert_eq!(builder.source_offset_at(3, 6), Some(21)); // end of the source
    }

    #[test]
    fn source_offset_at_resolves_earlier_columns_after_later_ones() {
        let mut builder: ArenaBuilder<Mdast> = ArenaBuilder::new("é😀 b\nplain".to_string());
        assert_eq!(builder.source_offset_at(1, 5), Some(7));
        assert_eq!(builder.source_offset_at(1, 2), Some(2));
        assert_eq!(builder.source_offset_at(1, 3), None);
        assert_eq!(builder.source_offset_at(1, 6), Some(8));
        assert_eq!(builder.source_offset_at(2, 3), Some(11));
        assert_eq!(builder.source_offset_at(2, 7), None);
        assert_eq!(builder.source_offset_at(1, 1), Some(0));
    }

    #[test]
    fn source_offset_at_rejects_positions_outside_the_source() {
        let mut builder: ArenaBuilder<Mdast> = ArenaBuilder::new("a😀\nb".to_string());
        assert_eq!(builder.source_offset_at(0, 1), None);
        assert_eq!(builder.source_offset_at(1, 0), None);
        assert_eq!(builder.source_offset_at(1, 3), None); // inside the surrogate pair
        assert_eq!(builder.source_offset_at(2, 3), None); // past the end of the line
        assert_eq!(builder.source_offset_at(3, 1), None); // past the last line
    }

    #[test]
    fn source_offset_at_agrees_with_counting_from_the_line_start_in_any_order() {
        let source = format!(
            "a😀\r\n{}\r{}\n\n{}é",
            "é*あ😀x".repeat(120),
            "b".repeat(300),
            "\u{10ffff}ὐ ".repeat(150)
        );
        let mut starts = vec![0];
        let bytes = source.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' || b == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
                starts.push(i + 1);
            }
        }
        let expected = |line: usize, column: u32| {
            let start = *starts.get(line.checked_sub(1)?)?;
            let end = starts.get(line).map_or(source.len(), |&next| next);
            let mut units = 0;
            for (i, ch) in source[start..end].char_indices() {
                if units + 1 == column {
                    return Some((start + i) as u32);
                }
                units += ch.len_utf16() as u32;
            }
            (units + 1 == column).then_some(end as u32)
        };
        let mut queries = Vec::new();
        for line in 0..=starts.len() + 1 {
            for column in 0..1200 {
                queries.push((line, column));
            }
        }
        let mut builder: ArenaBuilder<Mdast> = ArenaBuilder::new(source.clone());
        let len = queries.len();
        for i in 0..len {
            let (line, column) = queries[i * 7919 % len];
            assert_eq!(
                builder.source_offset_at(line as u32, column),
                expected(line, column),
                "line {line} column {column}"
            );
        }
    }

    #[test]
    fn lookups_in_tree_order_on_a_long_line_stay_linear() {
        let n = 20_000;
        let mut builder: ArenaBuilder<Mdast> = ArenaBuilder::new("*é*".repeat(n as usize));
        for i in 0..n {
            for column in [3 * i + 1, 3 * i + 4, 3 * i + 2, 3 * i + 3] {
                let byte = 4 * i + [0, 1, 3, 4][(column - 3 * i - 1) as usize];
                assert_eq!(builder.source_offset_at(1, column), Some(byte));
            }
        }
    }
}
