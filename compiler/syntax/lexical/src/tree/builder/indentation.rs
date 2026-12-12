use std::ops::Range;

use rayc_qbice::Interner;
use rayc_source_file::AbsoluteSpan;

use super::Builder;
use crate::{
    error::{
        self, AvailableIndentation, ExpectIndentation, InvalidIndentation,
        InvalidNewIndentationLevel,
    },
    tree::{FragmentKind, Indentation},
};

const TAB_INDENT_SIZE: usize = 4;

/// A block opened by a `:` before a new line, which is not closed yet.
#[derive(Debug)]
pub(super) struct OpenBlock {
    /// The indentation of the lines of the block, set by its first line.
    size: Option<usize>,
    colon_span: AbsoluteSpan,

    /// The index of the `:` in [`Builder::nodes`].
    colon_index: usize,
}

impl<I: Interner> Builder<'_, I> {
    pub(super) fn open_indentation_block(&mut self) {
        let colon_index = self.nodes.len() - 2;
        let colon = self.nodes[colon_index].as_leaf().unwrap().span;

        self.blocks.push(OpenBlock {
            size: None,
            colon_span: AbsoluteSpan::new(colon.start.offset, colon.end.offset, colon.source_id),
            colon_index,
        });
    }

    pub(super) fn start_line(&mut self, indentation: Option<AbsoluteSpan>, span: AbsoluteSpan) {
        let size = self.indentation_size_of(indentation);

        if self.is_continuation_line(size) {
            self.join_continuation_line();
            return;
        }

        if self.blocks_in_scope().is_empty() {
            return;
        }

        if self.blocks.last().unwrap().size.is_none() && self.start_block(size, span) {
            return;
        }

        self.close_blocks_outside(size, span);
    }

    fn blocks_in_scope(&self) -> Range<usize> {
        self.delimiters.last().map_or(0, |x| x.indentation_block_depth)..self.blocks.len()
    }

    fn indentation_size_of(&self, indentation: Option<AbsoluteSpan>) -> usize {
        indentation.map_or(0, |x| {
            self.source_file()
                .chars_range(x.start..x.end)
                .map(|x| if x == '\t' { TAB_INDENT_SIZE } else { 1 })
                .sum()
        })
    }

    fn is_continuation_line(&self, size: usize) -> bool {
        let scope = self.blocks_in_scope();

        let block_size = if scope.is_empty() {
            // the parser ignores new lines in a delimiter anyway
            if !self.delimiters.is_empty() {
                return false;
            }

            0
        } else {
            // a block without a size yet is started by this line
            let Some(size) = self.blocks[scope.end - 1].size else {
                return false;
            };

            size
        };

        size > block_size
    }

    fn join_continuation_line(&mut self) {
        let token_index = self.nodes.len() - 1;
        let first_new_line = self.nodes[..token_index]
            .iter()
            .rposition(|x| !x.is_new_line())
            .map_or(0, |index| index + 1);

        let start = *self.nodes[first_new_line].as_leaf().unwrap().start_location();
        self.nodes.drain(first_new_line..token_index);

        let token = self.nodes.last_mut().unwrap().as_leaf_mut().unwrap();
        token.prior_insignificant.as_mut().expect("a deeper line is indented").start = start;
    }

    fn start_block(&mut self, size: usize, span: AbsoluteSpan) -> bool {
        let block = self.blocks.last().unwrap();
        let enclosing = self.blocks[self.blocks_in_scope()]
            .iter()
            .rev()
            .find_map(|x| Some((x.size?, x.colon_span)));

        if size == 0 {
            self.handler().receive(error::Error::ExpectIndentation(ExpectIndentation {
                span,
                indentation_start: block.colon_span,
            }));
        } else if let Some((enclosing_size, enclosing_colon)) = enclosing
            && size <= enclosing_size
        {
            self.handler().receive(error::Error::InvalidNewIndentationLevel(
                InvalidNewIndentationLevel {
                    span,
                    previous_indentation_span: enclosing_colon,
                    latest_indentation: enclosing_size,
                    found_indentation: size,
                },
            ));
        } else {
            self.blocks.last_mut().unwrap().size = Some(size);
            return true;
        }

        self.close_empty_block();
        false
    }

    fn close_blocks_outside(&mut self, size: usize, span: AbsoluteSpan) {
        let scope = self.blocks_in_scope();

        let count = if size == 0 || self.is_out_of_delimiter_blocks(size) {
            scope.len()
        } else if let Some((index, closest_size)) = self.closest_block(size) {
            // the line stays in the closest block
            if closest_size != size {
                self.report_invalid_indentation(size, span);
            }

            scope.end - index - 1
        } else {
            // no block has a line to match against yet
            0
        };

        self.close_indentation_blocks(count);
    }

    fn is_out_of_delimiter_blocks(&self, size: usize) -> bool {
        self.delimiters.last().is_some_and(|delimiter| {
            self.blocks
                .get(delimiter.indentation_block_depth)
                .and_then(|x| x.size)
                .is_some_and(|outermost| size < outermost)
        })
    }

    fn closest_block(&self, size: usize) -> Option<(usize, usize)> {
        self.blocks
            .iter()
            .enumerate()
            .skip(self.blocks_in_scope().start)
            .rev()
            .filter_map(|(index, block)| Some((index, block.size?)))
            .min_by_key(|(_, block_size)| block_size.abs_diff(size))
    }

    fn report_invalid_indentation(&self, size: usize, span: AbsoluteSpan) {
        let available_indentations = self.blocks[self.blocks_in_scope()]
            .iter()
            .filter_map(|x| {
                Some(AvailableIndentation { colon_span: x.colon_span, indentation_size: x.size? })
            })
            .collect();

        self.handler().receive(error::Error::InvalidIndentation(InvalidIndentation {
            span,
            found_indentation: size,
            available_indentations,
        }));
    }

    pub(super) fn close_indentation_blocks(&mut self, count: usize) {
        self.close_blocks_before(count, self.nodes.len() - 1);
    }

    pub(super) fn close_every_block(&mut self) {
        self.close_blocks_before(self.blocks.len(), self.nodes.len());
    }

    fn close_blocks_before(&mut self, count: usize, limit: usize) {
        if count == 0 {
            return;
        }

        // the new lines after the last line of a block are outside of it
        let mut end_index = self.nodes[..limit]
            .iter()
            .rposition(|x| !x.is_new_line())
            .expect("the colon of a block is before it")
            + 1;

        for _ in 0..count {
            let colon_index = self.close_innermost_block(end_index);

            // the enclosing block ends right after this one
            end_index = colon_index + 1;
        }
    }

    fn close_empty_block(&mut self) {
        let colon_index = self.blocks.last().unwrap().colon_index;
        self.close_innermost_block(colon_index + 2);
    }

    fn close_innermost_block(&mut self, end_index: usize) -> usize {
        let block = self.blocks.pop().unwrap();

        // a block without a line still holds its `:` and new line
        let end_index = end_index.max(block.colon_index + 2);

        // the node after a branch starts at its end, which its locations are
        // relative to
        let end = self
            .nodes
            .get(end_index)
            .map_or(self.source_file().len_bytes(), |x| x.flat_start(&self.arena));

        let mut nodes = self.nodes.drain(block.colon_index..end_index);
        let colon = nodes.next().unwrap().into_punctuation();
        let new_line = nodes.next().unwrap().into_new_line();
        let nodes = nodes.collect();

        let start = colon.start_location().offset;
        let indentation =
            Indentation { indentation_size: block.size.unwrap_or(0), colon, new_line };
        self.insert_fragment(
            block.colon_index,
            FragmentKind::Indentation(indentation),
            nodes,
            start,
            end,
        );

        block.colon_index
    }
}
