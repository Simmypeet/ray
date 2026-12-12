//! Responsible for structuring the stream of tokens into a tree-like structure.

use derive_more::Deref;
use enum_as_inner::EnumAsInner;
use getset::CopyGetters;
use qbice::{Decode, Encode, Identifiable, StableHash, stable_hash::StableHasher};
use rayc_arena::{Arena, ID, state};
use rayc_handler::Handler;
use rayc_qbice::Interner;
use rayc_source_file::{AbsoluteSpan, ByteIndex, GlobalSourceID, Location, SourceFile, Span};
use strum_macros::EnumIter;

use crate::{
    error,
    token::{Kind, NewLine, Punctuation, Tokenizer},
};

#[cfg(any(test, feature = "arbitrary"))]
pub mod arbitrary;

mod branch_id;
mod builder;

/// Representing kinds of delimiter character pair that are used to enclose
/// a region of code.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, EnumIter, Encode, Decode, StableHash,
)]
pub enum DelimiterKind {
    /// A parenthesis: `(`.
    Parenthesis,
    /// A brace: `{`.
    Brace,
    /// A bracket: `[`.
    Bracket,
}

impl DelimiterKind {
    /// Gets the opening character of the delimiter kind.
    #[must_use]
    pub const fn opening_character(self) -> char {
        match self {
            Self::Parenthesis => '(',
            Self::Brace => '{',
            Self::Bracket => '[',
        }
    }

    /// Gets the closing character of the delimiter kind.
    #[must_use]
    pub const fn closing_character(self) -> char {
        match self {
            Self::Parenthesis => ')',
            Self::Brace => '}',
            Self::Bracket => ']',
        }
    }

    /// The kind of delimiter that `character` opens, if any.
    const fn opened_by(character: char) -> Option<Self> {
        match character {
            '(' => Some(Self::Parenthesis),
            '{' => Some(Self::Brace),
            '[' => Some(Self::Bracket),
            _ => None,
        }
    }

    /// The kind of delimiter that `character` closes, if any.
    const fn closed_by(character: char) -> Option<Self> {
        match character {
            ')' => Some(Self::Parenthesis),
            '}' => Some(Self::Brace),
            ']' => Some(Self::Bracket),
            _ => None,
        }
    }
}

/// The represents how the token nodes are structured in a fragment.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, EnumAsInner, StableHash,
)]
pub enum FragmentKind {
    /// The token nodes are enclosed by a pair of delimiters.
    Delimiter(Delimiter),

    /// The token nodes are grouped by having the same indentation level.
    Indentation(Indentation),
}

/// Represents a delimiter pair such as `( ... )`, `{ ... }`, or `[ ... ]`
/// delimiters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub struct Delimiter {
    /// The opening delimiter.
    pub open: Punctuation<RelativeLocation>,

    /// The closing delimiter.
    pub close: Punctuation<RelativeLocation>,

    /// The type of delimiter.
    pub delimiter: DelimiterKind,
}

/// The token stream is grouped by having the same indentation level. The
/// indentation group is started by a colon followed by a newline character.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub struct Indentation {
    /// The indentation level of the group (in space or tab characters count,
    /// not how many levels deep).
    pub indentation_size: usize,

    /// The colon character signifying the start of the indentation group.
    pub colon: Punctuation<RelativeLocation>,

    /// The new line character that follows the colon.
    ///
    /// The language expect that if a colon is immediately followed by a
    /// newline, then a new indentation level is started.
    pub new_line: NewLine<RelativeLocation>,
}

/// Specifiying the position in the branch (begin or end) that will be used for
/// calculating the relative offset of the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum OffsetMode {
    /// Relative to the start byte of the branch.
    ///
    /// The position is offset from the starting byte of the branch's delimiter
    /// token. For example, in a parenthesis-delimited fragment `( ... )`,
    /// the offset is calculated from the start byte of the `(` token
    /// (including the leading insignificant tokens before the `(` token).
    /// Same applies to the indentation, where the offset is calculated from
    /// the starting byte of the colon token.
    Start,

    /// Relative to the end byte of the branch.
    End,
}

/// A relative location in the source code that is relative to a branch in the
/// token tree.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    StableHash,
    Identifiable,
)]
pub struct RelativeLocation {
    /// The byte offset from the branch.
    pub offset: ByteIndex,

    /// Signifies where to start the offset from the branch (start or end).
    pub mode: OffsetMode,

    /// The branch ID that this relative location is relative to.
    pub relative_to: ID<Branch>,
}

/// A type alias for the [`Span`] that uses [`RelativeLocation`] as its source
/// location.
pub type RelativeSpan = Span<RelativeLocation>;

/// A tree node used for representing a particular token in the source code.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, EnumAsInner, StableHash,
)]
#[allow(missing_docs)]
pub enum Node {
    Leaf(Kind<RelativeLocation>),
    Branch(ID<Branch>),
}

/// Represents a branch that has a [`FragmentKind`] as its kind.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub struct FragmentBranch {
    /// The kind of fragment this branch represents.
    pub fragment_kind: FragmentKind,

    /// The starting location of this branch in the source code.
    pub starting_location: RelativeLocation,

    /// The ID to the parent branch of this fragment.
    pub parent: ID<Branch>,
}

/// Represents the kind of branch in the token tree.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, EnumAsInner, StableHash,
)]
#[allow(missing_docs, clippy::large_enum_variant)]
pub enum BranchKind {
    Fragment(FragmentBranch),

    /// The root branch of the token tree.
    Root,
}

/// Represents a branch node in the token tree.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub struct Branch {
    /// The kind of branch this is.
    pub kind: BranchKind,

    /// The collection of nodes that are children of this branch.
    pub nodes: Vec<Node>,

    /// The absolute start byte index of this branch in the source code.
    pub absolute_start_byte_index: ByteIndex,

    /// The absolute end byte index (exclusive) of this branch in the source
    /// code.
    pub absolute_end_byte_index: ByteIndex,
}

impl Branch {
    /// Gets the ID of the parent branch of this branch.
    #[must_use]
    pub const fn parent(&self) -> Option<ID<Self>> {
        match &self.kind {
            BranchKind::Fragment(fragment) => Some(fragment.parent),
            BranchKind::Root => None,
        }
    }
}

/// The constant ID that every [`Tree`] will use as the root branch ID.
pub const ROOT_BRANCH_ID: ID<Branch> = ID::new(0);

/// Represents the token tree where each of the branches are the fragments
/// in the token stream.
///
/// This is useful for easy traversal of the tree and for incremental
/// compilation compatibility.
///
/// A line indented deeper than its block without a `:` opening one continues
/// the previous line: the new lines between them have no token of their own.
#[derive(Debug, Clone, Deref, Encode, Decode, CopyGetters, Identifiable)]
pub struct Tree {
    #[deref]
    arena: Arena<Branch, state::Default>,

    /// The source ID of the source code that this tree is built from.
    #[get_copy = "pub"]
    source_id: GlobalSourceID,
}

impl StableHash for Tree {
    fn stable_hash<H: StableHasher + ?Sized>(&self, state: &mut H) {
        self.source_id.stable_hash(state);
        self.arena.stable_hash(state);
    }
}

impl PartialEq for Tree {
    fn eq(&self, other: &Self) -> bool {
        self.source_id == other.source_id && self.arena == other.arena
    }
}

impl Eq for Tree {}

impl Tree {
    /// Creates a new [`Tree`] from the given source code and source ID.
    ///
    /// The `source_id` will be assigned to all the spans in the tree.
    pub fn from_source<I: Interner>(
        source: &SourceFile,
        source_id: GlobalSourceID,
        interner: &I,
        handler: &dyn Handler<error::Error>,
    ) -> Self {
        Self::from_tokenizer(Tokenizer::new(source, source_id, interner, handler))
    }

    /// Creates a new [`Tree`] as [`Self::from_source`] does, with the hole
    /// lexed at the cursor `hole`: see [`crate::kind::Hole`].
    ///
    /// The hole is placed in the tree as a word typed at the cursor would be,
    /// such as in the indentation block of the line it is on.
    ///
    /// This is generally used in completion.
    pub fn from_source_with_hole<I: Interner>(
        source: &SourceFile,
        source_id: GlobalSourceID,
        interner: &I,
        handler: &dyn Handler<error::Error>,
        hole: ByteIndex,
    ) -> Self {
        Self::from_tokenizer(Tokenizer::new(source, source_id, interner, handler).with_hole(hole))
    }

    /// Creates a new [`Tree`] from the tokens of `tokenizer`.
    fn from_tokenizer<I: Interner>(tokenizer: Tokenizer<'_, I>) -> Self {
        builder::Builder::new(tokenizer).build()
    }

    /// Gets the `prior_insignificant` span of the first token in the fragment.
    #[must_use]
    pub fn first_fragment_token_insignificant_span(
        &self,
        branch_id: ID<Branch>,
    ) -> Option<&RelativeSpan> {
        let branch = &self[branch_id];
        match &branch.kind {
            BranchKind::Fragment(fragment_branch) => match &fragment_branch.fragment_kind {
                FragmentKind::Delimiter(delimiter) => delimiter.open.prior_insignificant.as_ref(),
                FragmentKind::Indentation(indentation) => {
                    indentation.colon.prior_insignificant.as_ref()
                }
            },

            BranchKind::Root => branch.nodes.first().and_then(|x| match x {
                Node::Leaf(token) => token.prior_insignificant.as_ref(),
                Node::Branch(id) => self.first_fragment_token_insignificant_span(*id),
            }),
        }
    }
}

impl Tree {
    /// Gets the absolute start byte of the given branch ID.
    #[must_use]
    pub fn absolute_start_byte_of(&self, id: ID<Branch>) -> ByteIndex {
        self.arena[id].absolute_start_byte_index
    }

    /// Gets the absolute end byte of the given branch ID.
    #[must_use]
    pub fn absoluate_end_byte_of(&self, id: ID<Branch>) -> ByteIndex {
        self.arena[id].absolute_end_byte_index
    }

    /// Calculates the absolute span of the given relative span.
    #[must_use]
    pub fn absolute_span_of(&self, relative_span: &RelativeSpan) -> AbsoluteSpan {
        let start = self.absolute_location_of(&relative_span.start);
        let end = self.absolute_location_of(&relative_span.end);

        AbsoluteSpan { start, end, source_id: relative_span.source_id }
    }

    /// Returns whether a cursor at `cursor`, a byte index between two
    /// characters, is at the given relative span. See
    /// [`Span::contains_cursor`].
    #[must_use]
    pub fn span_contains_cursor(&self, relative_span: &RelativeSpan, cursor: ByteIndex) -> bool {
        self.absolute_span_of(relative_span).contains_cursor(cursor)
    }

    /// Calculates the absolute location of the given relative location.
    #[must_use]
    pub fn absolute_location_of(&self, relative_location: &RelativeLocation) -> ByteIndex {
        absolute_location_in(&self.arena, relative_location)
    }
}

impl Location<&Tree> for RelativeLocation {
    fn to_absolute_index(&self, _: &SourceFile, context: &Tree) -> ByteIndex {
        context.absolute_location_of(self)
    }
}

/// Calculates the absolute location of `location` in the tree of `arena`.
fn absolute_location_in(
    arena: &Arena<Branch, state::Default>,
    location: &RelativeLocation,
) -> ByteIndex {
    let branch = &arena[location.relative_to];
    let base_offset = match location.mode {
        OffsetMode::Start => branch.absolute_start_byte_index,
        OffsetMode::End => branch.absolute_end_byte_index,
    };

    location.offset + base_offset
}

#[cfg(test)]
mod test;
