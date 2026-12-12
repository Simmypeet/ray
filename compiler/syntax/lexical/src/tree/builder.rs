use rayc_arena::{Arena, ID, state};
use rayc_handler::Handler;
use rayc_qbice::Interner;
use rayc_source_file::{AbsoluteSpan, ByteIndex, SourceFile};

use super::{
    Branch, BranchKind, Delimiter, DelimiterKind, FragmentBranch, FragmentKind, Node, OffsetMode,
    ROOT_BRANCH_ID, RelativeLocation, RelativeSpan, Tree, branch_id::assign_branch_ids,
};
use crate::{
    error::{self, MismatchedClosingDelimiter, UndelimitedDelimiter, UnexpectedClosingDelimiter},
    token::{self, NewLine, Punctuation, Token, Tokenizer},
};

mod indentation;
mod relative;

#[derive(Debug)]
struct OpenDelimiter {
    kind: DelimiterKind,
    span: AbsoluteSpan,

    /// The index of the opening delimiter in [`Builder::nodes`].
    openning_delimiter_node_index: usize,

    /// How many blocks are open outside of the delimiter, which no line
    /// inside it can close.
    indentation_block_depth: usize,
}

pub(super) struct Builder<'a, I> {
    tokenizer: Tokenizer<'a, I>,
    delimiters: Vec<OpenDelimiter>,
    blocks: Vec<indentation::OpenBlock>,

    /// The nodes of the branches that are not closed yet.
    nodes: Vec<Node>,
    arena: Arena<Branch, state::Default>,

    /// The last provisional ID given to a branch: see [`assign_branch_ids`].
    provisional_branch_id: u64,
}

impl<'a, I: Interner> Builder<'a, I> {
    pub(super) fn new(tokenizer: Tokenizer<'a, I>) -> Self {
        Self {
            tokenizer,
            delimiters: Vec::new(),
            blocks: Vec::new(),
            nodes: Vec::new(),
            arena: Arena::new(),
            provisional_branch_id: 0,
        }
    }

    pub(super) fn build(mut self) -> Tree {
        while let Some(token) = self.tokenizer.next() {
            self.push(token);
        }

        self.finish()
    }

    fn push(&mut self, token: token::Kind<ByteIndex>) {
        let Token { kind, span, prior_insignificant } = token;
        let punctuation = kind.as_punctuation().map(|x| **x);
        let starts_line = !kind.is_new_line() && self.ends_with_new_line();
        let opens_indentation_block = kind.is_new_line() && self.ends_with_colon();

        self.nodes.push(Node::Leaf(Token {
            kind,
            span: flat_span(span),
            prior_insignificant: prior_insignificant.map(flat_span),
        }));

        // a line starting with a closing delimiter is placed in no block
        if let Some(delimiter) = punctuation.and_then(DelimiterKind::closed_by) {
            self.close_delimiter(delimiter, span);
            return;
        }

        if starts_line {
            self.start_line(prior_insignificant, span);
        }

        if let Some(delimiter) = punctuation.and_then(DelimiterKind::opened_by) {
            self.delimiters.push(OpenDelimiter {
                kind: delimiter,
                span,
                openning_delimiter_node_index: self.nodes.len() - 1,
                indentation_block_depth: self.blocks.len(),
            });
        } else if opens_indentation_block {
            self.open_indentation_block();
        }
    }

    fn ends_with_new_line(&self) -> bool { self.nodes.last().is_some_and(Node::is_new_line) }

    fn ends_with_colon(&self) -> bool {
        self.nodes
            .last()
            .and_then(|x| x.as_leaf())
            .and_then(|x| x.kind.as_punctuation())
            .is_some_and(|x| **x == ':')
    }

    fn close_delimiter(&mut self, kind: DelimiterKind, span: AbsoluteSpan) {
        let Some(open) = self.delimiters.pop() else {
            self.handler().receive(error::Error::UnexpectedClosingDelimiter(
                UnexpectedClosingDelimiter { span, closing_delimiter: kind },
            ));
            return;
        };

        // the delimiter is closed nonetheless
        if open.kind != kind {
            self.handler().receive(error::Error::MismatchedClosingDelimiter(
                MismatchedClosingDelimiter {
                    span,
                    opening_span: open.span,
                    closing_delimiter: kind,
                    opening_delimiter: open.kind,
                },
            ));
        }

        // any openning indentation block inside the delimiter is forcedly
        // closed
        let closing_indentation_count = self.blocks.len() - open.indentation_block_depth;
        self.close_indentation_blocks(closing_indentation_count);

        let close = self.nodes.pop().unwrap().into_punctuation();
        let mut nodes = self.nodes.drain(open.openning_delimiter_node_index..);
        let open_token = nodes.next().unwrap().into_punctuation();

        // now only contains the body of the fragment, openning and closing
        // delimiters aren't included
        let nodes = nodes.collect();

        let start = open_token.start_location().offset;
        let end = close.span.end.offset;
        let delimiter = Delimiter { open: open_token, close, delimiter: kind };
        self.insert_fragment(
            open.openning_delimiter_node_index,
            FragmentKind::Delimiter(delimiter),
            nodes,
            start,
            end,
        );
    }

    fn insert_fragment(
        &mut self,
        openning_delimiter_node_index: usize,
        mut kind: FragmentKind,
        mut body_nodes: Vec<Node>,
        start: ByteIndex,
        end: ByteIndex,
    ) {
        let id = self.provisional_branch_id();
        relative::make_fragment_relative(&mut self.arena, id, start, &mut kind, &mut body_nodes);

        let fragment = FragmentBranch {
            fragment_kind: kind,
            starting_location: flat_location(start),
            parent: ROOT_BRANCH_ID,
        };

        self.arena
            .insert_with_id(id, Branch {
                kind: BranchKind::Fragment(fragment),
                nodes: body_nodes,
                absolute_start_byte_index: start,
                absolute_end_byte_index: end,
            })
            .unwrap();

        self.nodes.insert(openning_delimiter_node_index, Node::Branch(id));
    }

    fn finish(mut self) -> Tree {
        self.close_every_block();
        relative::make_root_relative(&mut self.arena, ROOT_BRANCH_ID, &mut self.nodes);

        let source = self.source_file();
        self.arena
            .insert_with_id(ROOT_BRANCH_ID, Branch {
                kind: BranchKind::Root,
                nodes: self.nodes,
                absolute_start_byte_index: 0,
                absolute_end_byte_index: source.len_bytes(),
            })
            .unwrap();

        let handler = self.tokenizer.handler();
        for delimiter in self.delimiters {
            handler.receive(error::Error::UndelimitedDelimiter(UndelimitedDelimiter {
                opening_span: delimiter.span,
                delimiter: delimiter.kind,
            }));
        }

        Tree { arena: assign_branch_ids(self.arena, source), source_id: self.tokenizer.source_id() }
    }

    const fn source_file(&self) -> &'a SourceFile { self.tokenizer.source_file() }

    fn handler(&self) -> &'a dyn Handler<error::Error> { self.tokenizer.handler() }

    const fn provisional_branch_id(&mut self) -> ID<Branch> {
        self.provisional_branch_id += 1;
        ID::new(self.provisional_branch_id)
    }
}

impl Node {
    fn is_new_line(&self) -> bool { self.as_leaf().is_some_and(|x| x.kind.is_new_line()) }

    fn into_punctuation(self) -> Punctuation<RelativeLocation> {
        self.into_leaf().unwrap().map_kind(|x| x.into_punctuation().unwrap())
    }

    fn into_new_line(self) -> NewLine<RelativeLocation> {
        self.into_leaf().unwrap().map_kind(|x| x.into_new_line().unwrap())
    }

    fn flat_start(&self, arena: &Arena<Branch, state::Default>) -> ByteIndex {
        match self {
            Self::Leaf(token) => token.start_location().offset,
            Self::Branch(id) => arena[*id].absolute_start_byte_index,
        }
    }
}

const fn flat_location(offset: ByteIndex) -> RelativeLocation {
    RelativeLocation { offset, mode: OffsetMode::Start, relative_to: ROOT_BRANCH_ID }
}

const fn flat_span(span: AbsoluteSpan) -> RelativeSpan {
    RelativeSpan {
        start: flat_location(span.start),
        end: flat_location(span.end),
        source_id: span.source_id,
    }
}
