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
    kind,
    token::{self, NewLine, Punctuation, Token, Tokenizer},
};

mod indentation;
mod relative;

pub(super) struct Builder<'a, I> {
    tokenizer: Tokenizer<'a, I>,
    scopes: Scopes,
    fragments: Fragments,
}

/// The root and the open delimiters, innermost last.
struct Scopes {
    root: Scope,
    delimiters: Vec<OpenDelimiter>,
}

struct OpenDelimiter {
    kind: DelimiterKind,
    open: Punctuation<RelativeLocation>,
    span: AbsoluteSpan,
    body: Scope,
}

/// The nodes of the root or of a delimiter, and the blocks open in it.
#[derive(Default)]
struct Scope {
    nodes: Vec<Node>,

    /// Innermost last; only lines of this scope can close them.
    blocks: Vec<indentation::OpenBlock>,
}

/// The closed fragments, under provisional IDs: see [`assign_branch_ids`].
struct Fragments {
    arena: Arena<Branch, state::Default>,
    last_id: u64,
}

impl<'a, I: Interner> Builder<'a, I> {
    pub(super) fn new(tokenizer: Tokenizer<'a, I>) -> Self {
        Self {
            tokenizer,
            scopes: Scopes { root: Scope::default(), delimiters: Vec::new() },
            fragments: Fragments { arena: Arena::new(), last_id: 0 },
        }
    }

    pub(super) fn build(mut self) -> Tree {
        while let Some(token) = self.next_token() {
            if token.kind.is_new_line() {
                self.push_new_line(token);
            } else {
                self.push_token(token);
            }
        }

        self.finish()
    }

    fn next_token(&mut self) -> Option<token::Kind<RelativeLocation>> {
        self.tokenizer.next().map(|Token { kind, span, prior_insignificant }| Token {
            kind,
            span: flat_span(span),
            prior_insignificant: prior_insignificant.map(flat_span),
        })
    }

    /// Pushes a token other than a new line, after its line is placed.
    fn push_token(&mut self, token: token::Kind<RelativeLocation>) {
        if let Some(kind) = token.kind.closed_delimiter() {
            self.close_delimiter(kind, token);
        } else if let Some(kind) = token.kind.opened_delimiter() {
            let span = unflatten_span(token.span);
            let open = unwrap_into_punctuation(token);
            self.scopes.delimiters.push(OpenDelimiter { kind, open, span, body: Scope::default() });
        } else {
            self.scopes.current_mut().nodes_mut().push(Node::Leaf(token));
        }
    }

    fn close_delimiter(&mut self, kind: DelimiterKind, token: token::Kind<RelativeLocation>) {
        let span = unflatten_span(token.span);
        let Some(open) = self.scopes.delimiters.pop() else {
            self.handler().receive(error::Error::UnexpectedClosingDelimiter(
                UnexpectedClosingDelimiter { span, closing_delimiter: kind },
            ));
            self.scopes.current_mut().nodes_mut().push(Node::Leaf(token));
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

        let close = unwrap_into_punctuation(token);
        let OpenDelimiter { open, mut body, .. } = open;
        body.close_every_block(close.start_location().offset, &mut self.fragments);

        let start = open.start_location().offset;
        let end = close.span.end.offset;
        let delimiter = Delimiter { open, close, delimiter: kind };
        let node =
            self.fragments.insert(FragmentKind::Delimiter(delimiter), body.nodes, start, end);

        self.scopes.current_mut().nodes_mut().push(node);
    }

    fn finish(mut self) -> Tree {
        let source = self.source_file();
        let handler = self.tokenizer.handler();

        for delimiter in &self.scopes.delimiters {
            handler.receive(error::Error::UndelimitedDelimiter(UndelimitedDelimiter {
                opening_span: delimiter.span,
                delimiter: delimiter.kind,
            }));
        }

        // an unclosed delimiter leaves its tokens in the enclosing scope
        while let Some(OpenDelimiter { open, mut body, .. }) = self.scopes.delimiters.pop() {
            body.close_every_block(source.len_bytes(), &mut self.fragments);

            let nodes = self.scopes.current_mut().nodes_mut();
            nodes.push(Node::Leaf(open.map_kind(kind::Kind::Punctuation)));
            nodes.append(&mut body.nodes);
        }

        let mut root = self.scopes.root;
        root.close_every_block(source.len_bytes(), &mut self.fragments);

        let mut arena = self.fragments.arena;
        relative::make_root_relative(&mut arena, ROOT_BRANCH_ID, &mut root.nodes);
        arena
            .insert_with_id(ROOT_BRANCH_ID, Branch {
                kind: BranchKind::Root,
                nodes: root.nodes,
                absolute_start_byte_index: 0,
                absolute_end_byte_index: source.len_bytes(),
            })
            .unwrap();

        Tree { arena: assign_branch_ids(arena, source), source_id: self.tokenizer.source_id() }
    }

    const fn source_file(&self) -> &'a SourceFile { self.tokenizer.source_file() }

    fn handler(&self) -> &'a dyn Handler<error::Error> { self.tokenizer.handler() }
}

impl Scopes {
    fn current(&self) -> &Scope { self.delimiters.last().map_or(&self.root, |x| &x.body) }

    fn current_mut(&mut self) -> &mut Scope {
        self.delimiters.last_mut().map_or(&mut self.root, |x| &mut x.body)
    }

    const fn in_delimiter(&self) -> bool { !self.delimiters.is_empty() }
}

impl Fragments {
    fn insert(
        &mut self,
        mut kind: FragmentKind,
        mut nodes: Vec<Node>,
        start: ByteIndex,
        end: ByteIndex,
    ) -> Node {
        self.last_id += 1;
        let id = ID::new(self.last_id);
        relative::make_fragment_relative(&mut self.arena, id, start, &mut kind, &mut nodes);

        let fragment = FragmentBranch {
            fragment_kind: kind,
            starting_location: flat_location(start),
            parent: ROOT_BRANCH_ID,
        };

        self.arena
            .insert_with_id(id, Branch {
                kind: BranchKind::Fragment(fragment),
                nodes,
                absolute_start_byte_index: start,
                absolute_end_byte_index: end,
            })
            .unwrap();

        Node::Branch(id)
    }
}

impl Node {
    fn is_new_line(&self) -> bool { self.as_leaf().is_some_and(|x| x.kind.is_new_line()) }

    fn is_colon(&self) -> bool {
        self.as_leaf().and_then(|x| x.kind.as_punctuation()).is_some_and(|x| **x == ':')
    }
}

impl kind::Kind {
    fn opened_delimiter(&self) -> Option<DelimiterKind> {
        self.as_punctuation().and_then(|x| DelimiterKind::opened_by(**x))
    }

    fn closed_delimiter(&self) -> Option<DelimiterKind> {
        self.as_punctuation().and_then(|x| DelimiterKind::closed_by(**x))
    }
}

fn unwrap_into_punctuation(token: token::Kind<RelativeLocation>) -> Punctuation<RelativeLocation> {
    token.map_kind(|x| x.into_punctuation().unwrap())
}

fn unwrap_into_new_line(token: token::Kind<RelativeLocation>) -> NewLine<RelativeLocation> {
    token.map_kind(|x| x.into_new_line().unwrap())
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

/// The absolute span of a span not yet made relative.
const fn unflatten_span(span: RelativeSpan) -> AbsoluteSpan {
    AbsoluteSpan::new(span.start.offset, span.end.offset, span.source_id)
}
