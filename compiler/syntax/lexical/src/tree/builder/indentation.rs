use rayc_qbice::Interner;
use rayc_source_file::{AbsoluteSpan, ByteIndex};

use super::{
    Builder, Fragments, Scope, unflatten_span, unwrap_into_new_line, unwrap_into_punctuation,
};
use crate::{
    error::{
        self, AvailableIndentation, ExpectIndentation, InvalidIndentation,
        InvalidNewIndentationLevel,
    },
    token::{self, NewLine, Punctuation},
    tree::{FragmentKind, Indentation, Node, RelativeLocation},
};

const TAB_INDENT_SIZE: usize = 4;

/// A block opened by a `:` before a new line, which is not closed yet.
pub(super) struct OpenBlock {
    colon: Punctuation<RelativeLocation>,
    new_line: NewLine<RelativeLocation>,

    /// The indentation of the lines of the block, set by its first line.
    size: usize,
    nodes: Vec<Node>,
}

impl<I: Interner> Builder<'_, I> {
    /// Pushes `new_line`, the blank lines after it and the next line.
    pub(super) fn push_new_line(&mut self, new_line: token::Kind<RelativeLocation>) {
        let colon = self.scopes.current_mut().nodes_mut().pop_if(|x| x.is_colon());

        let mut blank_lines = Vec::new();
        let first_non_line_token = loop {
            match self.next_token() {
                Some(token) if token.kind.is_new_line() => blank_lines.push(Node::Leaf(token)),
                token => break token,
            }
        };

        let line_starts_block = if let Some(colon) = colon {
            let colon = unwrap_into_punctuation(colon.into_leaf().unwrap());
            self.open_block(
                colon,
                unwrap_into_new_line(new_line),
                blank_lines,
                first_non_line_token.as_ref(),
            )
        } else {
            let nodes = self.scopes.current_mut().nodes_mut();
            nodes.push(Node::Leaf(new_line));
            nodes.extend(blank_lines);

            false
        };

        let Some(mut line) = first_non_line_token else {
            return;
        };

        if !line_starts_block {
            self.start_line(&mut line);
        }

        self.push_token(line);
    }

    /// Opens the block of `colon`; returns whether `line` is its first line.
    fn open_block(
        &mut self,
        colon: Punctuation<RelativeLocation>,
        new_line: NewLine<RelativeLocation>,
        blank_lines: Vec<Node>,
        first_non_line_token: Option<&token::Kind<RelativeLocation>>,
    ) -> bool {
        let mut block = OpenBlock { colon, new_line, size: 0, nodes: blank_lines };
        let size = first_non_line_token.and_then(|x| self.first_line_size(x, block.colon_span()));
        let line_start = first_non_line_token
            .map_or(self.source_file().len_bytes(), |x| x.start_location().offset);

        let scope = self.scopes.current_mut();

        if let Some(size) = size {
            block.size = size;
            scope.blocks.push(block);

            true
        } else {
            // the block is left without a line
            scope.blocks.push(block);
            scope.close_blocks(1, line_start, &mut self.fragments);

            false
        }
    }

    /// The indentation of `line` if it can be the first line of a block.
    fn first_line_size(
        &self,
        line: &token::Kind<RelativeLocation>,
        colon_span: AbsoluteSpan,
    ) -> Option<usize> {
        // the closing delimiter closes the block too
        if line.kind.closed_delimiter().is_some() {
            return None;
        }

        let size = self.indentation_size_of(line);
        let span = unflatten_span(line.span);
        let enclosing = self.scopes.current().blocks.last();

        if size == 0 {
            self.handler().receive(error::Error::ExpectIndentation(ExpectIndentation {
                span,
                indentation_start: colon_span,
            }));
            None
        } else if let Some(enclosing) = enclosing
            && size <= enclosing.size
        {
            self.handler().receive(error::Error::InvalidNewIndentationLevel(
                InvalidNewIndentationLevel {
                    span,
                    previous_indentation_span: enclosing.colon_span(),
                    latest_indentation: enclosing.size,
                    found_indentation: size,
                },
            ));
            None
        } else {
            Some(size)
        }
    }

    /// Places the line starting with `token` in its block.
    fn start_line(&mut self, token: &mut token::Kind<RelativeLocation>) {
        // a line starting with a closing delimiter is placed in no block
        if token.kind.closed_delimiter().is_some() {
            return;
        }

        let size = self.indentation_size_of(token);
        if self.is_continuation_line(size) {
            self.scopes.current_mut().join_continuation_line(token);
            return;
        }

        self.close_blocks_outside(size, unflatten_span(token.span), token.start_location().offset);
    }

    fn indentation_size_of(&self, token: &token::Kind<RelativeLocation>) -> usize {
        token.prior_insignificant.map_or(0, |x| {
            self.source_file()
                .chars_range(x.start.offset..x.end.offset)
                .map(|x| if x == '\t' { TAB_INDENT_SIZE } else { 1 })
                .sum()
        })
    }

    fn is_continuation_line(&self, size: usize) -> bool {
        let block_size = match self.scopes.current().blocks.last() {
            Some(block) => block.size,

            // the parser ignores new lines in a delimiter anyway
            None if self.scopes.in_delimiter() => return false,

            None => 0,
        };

        size > block_size
    }

    fn close_blocks_outside(&mut self, size: usize, span: AbsoluteSpan, line_start: ByteIndex) {
        let scope = self.scopes.current();

        let count = if size == 0 || self.is_out_of_delimiter_blocks(size) {
            scope.blocks.len()
        } else if let Some((index, closest_size)) = scope.closest_block(size) {
            // the line stays in the closest block
            if closest_size != size {
                self.report_invalid_indentation(size, span);
            }

            scope.blocks.len() - index - 1
        } else {
            0
        };

        self.scopes.current_mut().close_blocks(count, line_start, &mut self.fragments);
    }

    fn is_out_of_delimiter_blocks(&self, size: usize) -> bool {
        self.scopes.in_delimiter()
            && self.scopes.current().blocks.first().is_some_and(|outermost| size < outermost.size)
    }

    fn report_invalid_indentation(&self, size: usize, span: AbsoluteSpan) {
        let available_indentations = self
            .scopes
            .current()
            .blocks
            .iter()
            .map(|x| AvailableIndentation { colon_span: x.colon_span(), indentation_size: x.size })
            .collect();

        self.handler().receive(error::Error::InvalidIndentation(InvalidIndentation {
            span,
            found_indentation: size,
            available_indentations,
        }));
    }
}

impl Scope {
    fn join_continuation_line(&mut self, token: &mut token::Kind<RelativeLocation>) {
        let new_lines = self.take_trailing_new_lines();
        let first = new_lines.first().expect("a line follows a new line");
        let start = *first.as_leaf().unwrap().start_location();

        token.prior_insignificant.as_mut().expect("a deeper line is indented").start = start;
    }

    fn closest_block(&self, size: usize) -> Option<(usize, usize)> {
        self.blocks
            .iter()
            .enumerate()
            .rev()
            .map(|(index, block)| (index, block.size))
            .min_by_key(|(_, block_size)| block_size.abs_diff(size))
    }

    pub(super) fn close_every_block(&mut self, next_start: ByteIndex, fragments: &mut Fragments) {
        self.close_blocks(self.blocks.len(), next_start, fragments);
    }

    /// Closes the innermost `count` blocks; `next_start` is where the token
    /// after them starts.
    fn close_blocks(&mut self, count: usize, next_start: ByteIndex, fragments: &mut Fragments) {
        if count == 0 {
            return;
        }

        // the new lines after the last line of a block are outside of it
        let new_lines = self.take_trailing_new_lines();
        let end =
            new_lines.first().map_or(next_start, |x| x.as_leaf().unwrap().start_location().offset);

        for _ in 0..count {
            let node = self.blocks.pop().unwrap().close(end, fragments);
            self.nodes_mut().push(node);
        }

        self.nodes_mut().extend(new_lines);
    }
}

impl OpenBlock {
    const fn colon_span(&self) -> AbsoluteSpan { unflatten_span(self.colon.span) }

    fn close(self, end: ByteIndex, fragments: &mut Fragments) -> Node {
        let start = self.colon.start_location().offset;
        let indentation =
            Indentation { indentation_size: self.size, colon: self.colon, new_line: self.new_line };

        fragments.insert(FragmentKind::Indentation(indentation), self.nodes, start, end)
    }
}

impl Scope {
    /// The nodes that the next token goes to.
    pub(super) fn nodes_mut(&mut self) -> &mut Vec<Node> {
        self.blocks.last_mut().map_or(&mut self.nodes, |x| &mut x.nodes)
    }

    /// Splits off the new lines ending the innermost open branch.
    fn take_trailing_new_lines(&mut self) -> Vec<Node> {
        let nodes = self.nodes_mut();
        let start = nodes.iter().rposition(|x| !x.is_new_line()).map_or(0, |x| x + 1);

        nodes.split_off(start)
    }
}
