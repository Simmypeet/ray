//! Contains the definition of the [`State`].

use std::collections::HashSet;

use enum_as_inner::EnumAsInner;
use getset::CopyGetters;
use qbice::{Decode, Encode, StableHash};
use rayc_arena::ID;
use rayc_hash::FxHashSet;
use rayc_lexical::{kind::Kind, token::Token, tree::ROOT_BRANCH_ID};
use rayc_qbice::Interner;

use crate::{
    abstract_tree::AbstractTree,
    cache::Cache,
    concrete_tree::{self, AstInfo, Tree},
    error::UnexpectedSyntax,
    expect::{self, Expected},
};

/// Represents the state machine of the parser. The parser will use this state
/// machine to scan the token tree and produce a syntax tree.
#[derive(Debug, CopyGetters)]
pub struct State<'a, 'cache, I> {
    /// The token tree that will be used to scan the source code.
    #[get_copy = "pub"]
    tree: &'a rayc_lexical::tree::Tree,

    /// The branch of the token tree that the parser is currently in.
    #[get_copy = "pub"]
    branch: &'a rayc_lexical::tree::Branch,

    /// The current cursor position in the token tree.
    #[get_copy = "pub"]
    cursor: Cursor,

    /// List of events that will be used to build the syntax tree at the end of
    /// parsing.
    events: Vec<Event>,

    /// Determines whether the new line character is considered a significant
    /// token.
    new_line_significant: bool,

    /// The current error that the parser encountered.
    ///
    /// # Invariant
    ///
    /// If the [`Error::expecteds`] is empty, it means that the parser doesn't
    /// encounter any error yet.
    current_error: UnexpectedSyntax,

    /// The errors that has already been emitted by the recovery mechanism.
    emitted_erorrs: Vec<UnexpectedSyntax>,

    /// The memoize table
    cache: &'cache mut Cache,

    /// The interner used by the parser.
    interner: &'a I,

    /// What the parser tried at the hole, if it is collected; see
    /// [`Self::collect_hole`].
    hole: Option<Hole>,
}

/// Every expectation the parser tried at the hole token, which matches none:
/// see [`rayc_lexical::kind::Hole`].
#[derive(Debug, Default)]
struct Hole {
    /// Every expectation tried at the hole, kept across backtracking and not
    /// replaced by labels.
    expecteds: FxHashSet<Expected>,

    /// Whether the error at the token has been emitted. The parser then
    /// recovers as if the token were missing, so the expectations it tries
    /// at the token afterwards, such as a binary operator after a dangling
    /// `.`, are not collected.
    emitted: bool,
}

/// Represents a snapshot of the parser state at a certain point in time. This
/// is used to implement the backtracking feature of the parser.
///
/// This tracks the "result" part of the state, which is the errors and events
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResultCheckpoint {
    emitted_error_count: usize,
    event_index: (usize, Option<usize>),
}

/// Represents a snapshot of the parser state at a certain point in time. This
/// is used to implement the backtracking feature of the parser.
///
/// This tracks the "state" part of the state, which is the cursor position
/// and the new line significant flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StateCheckpoint {
    node_index: usize,
    new_line_significant: bool,
}

impl StateCheckpoint {
    /// Returns the node index of the cursor in the branch.
    #[must_use]
    pub const fn node_index(&self) -> usize { self.node_index }
}

/// Represents a snapshot of the [`State`] at a certain point in time that can
/// be restored later. This is used to implement the backtracking feature of
/// the parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs)]
pub struct Checkpoint {
    pub(crate) state: StateCheckpoint,
    pub(crate) result: ResultCheckpoint,
}

/// Used for representing the position where the parser is in the token tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub struct Cursor {
    /// In which branch of the token tree the parser is currently in.
    pub branch_id: ID<rayc_lexical::tree::Branch>,

    /// The node index in the branch that the [`Cursor::branch_id`] points to.
    pub node_index: usize,
}

impl Default for Cursor {
    fn default() -> Self { Self { branch_id: ROOT_BRANCH_ID, node_index: usize::default() } }
}

impl<'a, 'cache, I: Interner> State<'a, 'cache, I> {
    /// Creates a new parser state machine that starts at the root of the
    /// token tree and the first node.
    #[must_use]
    pub(crate) fn new(
        tree: &'a rayc_lexical::tree::Tree,
        cache: &'cache mut Cache,
        interner: &'a I,
    ) -> Self {
        Self {
            events: Vec::with_capacity(tree[rayc_lexical::tree::ROOT_BRANCH_ID].nodes.len()),
            tree,
            branch: &tree[rayc_lexical::tree::ROOT_BRANCH_ID],
            cursor: Cursor { branch_id: rayc_lexical::tree::ROOT_BRANCH_ID, node_index: 0 },
            new_line_significant: false,
            emitted_erorrs: Vec::default(),
            current_error: UnexpectedSyntax {
                expecteds: HashSet::default(),
                at: Cursor { branch_id: rayc_lexical::tree::ROOT_BRANCH_ID, node_index: 0 },
                source_id: tree.source_id(),
            },
            cache,
            interner,
            hole: None,
        }
    }

    /// Collects every expectation the parser tries at the hole token until it
    /// recovers from the error there.
    ///
    /// No expectation matches the hole, so the expectations are the ones the
    /// diagnostic at the hole would list, before labels replace them. They
    /// are taken with [`Self::into_hole_expecteds`].
    pub(crate) fn collect_hole(&mut self) { self.hole = Some(Hole::default()); }

    /// Returns the expectations collected at the hole, or an empty set if
    /// they are not collected.
    pub(crate) fn into_hole_expecteds(self) -> FxHashSet<Expected> {
        self.hole.map(|hole| hole.expecteds).unwrap_or_default()
    }

    /// Collects `expected`, an expectation tried at the hole, unless the
    /// parser has recovered from the error there.
    pub fn add_hole_expected(&mut self, expected: Expected) {
        if let Some(hole) = &mut self.hole
            && !hole.emitted
        {
            hole.expecteds.insert(expected);
        }
    }

    /// Returns whether `at` points to the hole token.
    fn is_hole_at(&self, at: Cursor) -> bool {
        self.tree[at.branch_id]
            .nodes
            .get(at.node_index)
            .and_then(rayc_lexical::tree::Node::as_leaf)
            .is_some_and(|token| token.kind.is_hole())
    }

    #[must_use]
    pub(crate) const fn state_checkpoint(&self) -> StateCheckpoint {
        StateCheckpoint {
            node_index: self.cursor.node_index,
            new_line_significant: self.new_line_significant,
        }
    }

    #[must_use]
    pub(crate) fn result_checkpoint(&self) -> ResultCheckpoint {
        ResultCheckpoint {
            emitted_error_count: self.emitted_erorrs.len(),
            event_index: (
                self.events.len(),
                // if the last event is a take event, need to remember the
                // number of tokens taken
                self.events
                    .last()
                    .and_then(|x| x.as_take().copied().or_else(|| x.as_error().copied())),
            ),
        }
    }

    /// Takes a snapshot of the current state and returns a [`Checkpoint`] which
    /// can be used to restore the state later using [`Self::restore`].
    #[must_use]
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint { state: self.state_checkpoint(), result: self.result_checkpoint() }
    }

    /// Restores the state to the given [`Checkpoint`]. This will restore the
    /// cursor position, the event list, and the error list to the state
    /// when the checkpoint was created.
    pub fn restore(&mut self, checkpoint: Checkpoint) {
        self.restore_state(checkpoint.state);
        self.restore_result(checkpoint.result);
    }

    pub(crate) fn restore_result(&mut self, checkpoint: ResultCheckpoint) {
        assert!(self.events.len() >= checkpoint.event_index.0);

        assert!(checkpoint.event_index.1.is_none_or(|saved_count| {
            self.events[checkpoint.event_index.0 - 1]
                .as_take()
                .or(self.events[checkpoint.event_index.0 - 1].as_error())
                .is_some_and(|current_count| *current_count >= saved_count)
        }));

        self.events.truncate(checkpoint.event_index.0);
        self.emitted_erorrs.truncate(checkpoint.emitted_error_count);

        if let Some(previous_count) = checkpoint.event_index.1 {
            match self.events.last_mut().expect("should have an event") {
                Event::Error(count) | Event::Take(count) => {
                    *count = previous_count;
                }
                Event::NewNode(_) | Event::FinishNode | Event::Inline(_) => {
                    unreachable!("should be a take or error event")
                }
            }
        }
    }

    pub(crate) const fn restore_state(&mut self, checkpoint: StateCheckpoint) {
        self.cursor.node_index = checkpoint.node_index;
        self.new_line_significant = checkpoint.new_line_significant;
    }

    /// Returns the current cursor position in the token tree.
    #[must_use]
    pub fn peek_no_skip(&self) -> Option<(&'a rayc_lexical::tree::Node, usize)> {
        let token = self.branch.nodes.get(self.cursor.node_index)?;

        Some((token, self.cursor.node_index))
    }

    /// Returns the token and its node index at the current cursor position.
    ///
    /// The state machine may skip over new line tokens if it's configured to
    /// do so.
    #[must_use]
    pub fn peek(&self) -> Option<(&'a rayc_lexical::tree::Node, usize)> {
        let mut current_tok_index = self.cursor.node_index;

        loop {
            let token = self.branch.nodes.get(current_tok_index)?;

            match token {
                rayc_lexical::tree::Node::Leaf(Token { kind: Kind::NewLine(_), .. }) => {
                    if self.new_line_significant {
                        return Some((token, current_tok_index));
                    }

                    current_tok_index += 1;
                }

                rayc_lexical::tree::Node::Branch(_) | rayc_lexical::tree::Node::Leaf(_) => {
                    return Some((token, current_tok_index));
                }
            }
        }
    }

    /// Adds an [`Event::Take`] event that takes the given number of tokens
    pub fn eat_token(&mut self, count: usize) {
        // do nothing if count is 0
        if count == 0 {
            return;
        }

        // already in the last event, don't waste a new event memory
        if let Some(take) = self.events.last_mut().and_then(|x| x.as_take_mut()) {
            *take += count;
        } else {
            self.events.push(Event::Take(count));
        }

        // update the cursor position
        self.cursor.node_index += count;
    }

    /// Adds an [`Event::Error`] event that takes the given number of tokens,
    /// which will be later used to construct an error node.
    pub fn eat_error(&mut self, count: usize) {
        // do nothing if count is 0
        if count == 0 {
            return;
        }

        // already in the last event, don't waste a new event memory
        if let Some(error) = self.events.last_mut().and_then(|x| x.as_error_mut()) {
            *error += count;
        } else {
            self.events.push(Event::Error(count));
        }

        // update the cursor position
        self.cursor.node_index += count;
    }

    /// The current branch id that the cursor is in.
    #[must_use]
    pub const fn branch_id(&self) -> ID<rayc_lexical::tree::Branch> { self.cursor.branch_id }

    /// Gets the absolute byte index of the starting location of the token
    /// pointer by the cursor.
    #[must_use]
    pub fn start_location_of_cursor(&self, cursor: Cursor) -> usize {
        let branch = &self.tree[cursor.branch_id];

        assert!(cursor.node_index <= branch.nodes.len(), "Cursor node index is out of bounds");

        if branch.nodes.len() == cursor.node_index {
            return self.tree.absoluate_end_byte_of(cursor.branch_id);
        }

        match &branch.nodes[cursor.node_index] {
            rayc_lexical::tree::Node::Leaf(token) => {
                self.tree.absolute_location_of(token.start_location())
            }
            rayc_lexical::tree::Node::Branch(id) => self.tree.absolute_start_byte_of(*id),
        }
    }

    /// Adds an error to the current error list.
    pub fn add_error(&mut self, errors: impl IntoIterator<Item = Expected>, at: Cursor) {
        // empty = no error, assign the current error
        if self.current_error.expecteds.is_empty() {
            self.current_error.at = at;
            let current_len = self.current_error.expecteds.len();
            self.current_error.expecteds.extend(errors);

            assert!(
                self.current_error.expecteds.len() > current_len,
                "Expected tokens should not be empty"
            );
            return;
        }

        // compare position between two, the one that is further will override
        // or if equal, merge the errors
        let current_offset = self.start_location_of_cursor(self.current_error.at);
        let new_offset = self.start_location_of_cursor(at);

        match current_offset.cmp(&new_offset) {
            std::cmp::Ordering::Less => {
                self.current_error.at = at;

                self.current_error.expecteds.clear();
                self.current_error.expecteds.extend(errors);
            }
            std::cmp::Ordering::Equal => {
                self.current_error.expecteds.extend(errors);
            }
            std::cmp::Ordering::Greater => {
                // do nothing, the current error is already the latest
                // error
            }
        }
    }

    /// Change the state's `new_line_significant` value to the given value
    /// and run the given operation. After the operation is done, the
    /// `new_line_significant` value will be restored to its original value.
    pub fn set_new_line_significant<T>(
        &mut self,
        new_line_significant: bool,
        op: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let old_new_line_significant = self.new_line_significant;
        self.new_line_significant = new_line_significant;

        let result = op(self);

        self.new_line_significant = old_new_line_significant;

        result
    }

    /// Returns the current node index in the branch.
    #[must_use]
    pub const fn node_index(&self) -> usize { self.cursor.node_index }

    /// Starts a new node with the given [`AstInfo`] and pushes it onto the
    /// stack. If [`AstInfo::step_into_fragment`] is present, the parser shall
    /// step into the fragment as well.
    ///
    /// If the node has an [`AbstractTree::label`] and fails without consuming
    /// any token, the expectations collected while parsing it are replaced by
    /// the label.
    pub fn start_node<A: AbstractTree>(
        &mut self,
        op: impl for<'x> FnOnce(&mut State<'a, 'x, I>) -> Result<(), crate::parser::Unexpected>,
    ) -> (Option<Result<(), crate::parser::Unexpected>>, bool) {
        let Some(label) = A::label() else {
            return self.start_unlabelled_node::<A>(op);
        };

        // collect the node's expectations apart from the ones collected
        // before it, so that they can be replaced by the label
        let start_offset = self.start_location_of_cursor(Cursor {
            branch_id: self.branch_id(),
            node_index: self.peek().map_or(self.branch.nodes.len(), |(_, index)| index),
        });
        let outer_error = std::mem::take(&mut self.current_error);

        let (result, stepped_into) = self.start_unlabelled_node::<A>(op);

        let mut node_error = std::mem::replace(&mut self.current_error, outer_error);

        // The node consumed nothing if it neither stepped into a fragment nor
        // got past its first significant token. The error can also be placed
        // before that token when the node made new lines significant.
        let failed = !matches!(result, Some(Ok(())));
        let consumed_nothing = !stepped_into
            && !node_error.expecteds.is_empty()
            && self.start_location_of_cursor(node_error.at) <= start_offset;

        if failed && consumed_nothing {
            node_error.expecteds.clear();
            node_error.expecteds.insert(label.into());
        }

        // merge the node's expectations back with the ones collected before
        if !node_error.expecteds.is_empty() {
            self.add_error(node_error.expecteds, node_error.at);
        }

        (result, stepped_into)
    }

    fn start_unlabelled_node<A: AbstractTree>(
        &mut self,
        op: impl for<'x> FnOnce(&mut State<'a, 'x, I>) -> Result<(), crate::parser::Unexpected>,
    ) -> (Option<Result<(), crate::parser::Unexpected>>, bool) {
        // step into the fragment
        if let Some(some_step_info) = A::step_into_fragment() {
            let starting_node_index = self.cursor.node_index;
            let Some((node, node_index)) = self.peek() else {
                self.add_error(std::iter::once(some_step_info.into()), Cursor {
                    branch_id: self.branch_id(),
                    node_index: self.branch.nodes.len(),
                });
                return (None, false);
            };

            // check if branch match the expected kind
            let Some((branch, branch_id)) = node.as_branch().copied().into_iter().find_map(|id| {
                let branch = &self.tree[id];
                let fragment = branch.kind.as_fragment()?;

                let expected_kind = match &fragment.fragment_kind {
                    rayc_lexical::tree::FragmentKind::Delimiter(delimiter) => {
                        expect::Fragment::Delimited(delimiter.delimiter)
                    }
                    rayc_lexical::tree::FragmentKind::Indentation(_) => {
                        expect::Fragment::Indentation
                    }
                };

                (expected_kind == some_step_info).then_some((branch, id))
            }) else {
                // not a branch
                self.add_error(std::iter::once(some_step_info.into()), Cursor {
                    branch_id: self.branch_id(),
                    node_index,
                });
                return (None, false);
            };

            // eat the token up until the fragment
            self.eat_token(node_index - starting_node_index);

            // start the event
            self.events.push(Event::NewNode(AstInfo {
                ast_type_id: A::STABLE_TYPE_ID,

                #[cfg(debug_assertions)]
                ast_name: std::any::type_name::<A>().to_string(),

                step_into_fragment: Some((branch_id, self.tree.source_id())),
            }));

            let mut state = State {
                tree: self.tree,
                branch,
                cursor: Cursor { branch_id, node_index: 0 },
                events: Vec::with_capacity(branch.nodes.len()),
                emitted_erorrs: Vec::new(),
                new_line_significant: false,
                current_error: std::mem::take(&mut self.current_error),
                cache: self.cache,
                interner: self.interner,
                hole: self.hole.take(),
            };

            // operate on the inner fragment state
            let result = op(&mut state);

            // A successful fragment parser must stop at the fragment boundary.
            // Failed parsers already hold a more specific expectation, so only
            // synthesize the structural boundary diagnostic on success.
            if result.is_ok()
                && let Some((_, node_index)) = state.peek()
            {
                state.emit_fragment_end_error(Cursor { branch_id: state.branch_id(), node_index });
            }

            self.events.push(Event::Inline(state.events));
            self.current_error = state.current_error;
            self.hole = state.hole;
            self.emitted_erorrs.append(&mut state.emitted_erorrs);
            self.cursor.node_index += 1; // step past the fragment

            // done event
            self.events.push(Event::FinishNode);

            (Some(result), true)
        } else {
            // no step into fragment, just start the event
            self.events.push(Event::NewNode(AstInfo {
                ast_type_id: A::STABLE_TYPE_ID,

                #[cfg(debug_assertions)]
                ast_name: std::any::type_name::<A>().to_string(),

                step_into_fragment: None,
            }));

            // operate on the inner state
            let result = op(self);

            // done event
            self.events.push(Event::FinishNode);

            (Some(result), false)
        }
    }

    /// Emits an error for a successfully parsed fragment that still contains
    /// a parser-visible token at `at`.
    fn emit_fragment_end_error(&mut self, at: Cursor) {
        let fragment = self.tree[at.branch_id]
            .kind
            .as_fragment()
            .expect("fragment end error must point inside a fragment");

        // Delimiter closers have a concrete spelling. Indentation blocks end
        // structurally at a dedent, which is not represented by a token.
        let expected = match &fragment.fragment_kind {
            rayc_lexical::tree::FragmentKind::Delimiter(delimiter) => match delimiter.delimiter {
                rayc_lexical::tree::DelimiterKind::Parenthesis => ')'.into(),
                rayc_lexical::tree::DelimiterKind::Brace => '}'.into(),
                rayc_lexical::tree::DelimiterKind::Bracket => ']'.into(),
            },
            rayc_lexical::tree::FragmentKind::Indentation(_) => expect::IndentationEnd.into(),
        };

        self.add_error(std::iter::once(expected), at);
        self.emit_error();
    }

    /// Removes the results that have been created between the two checkpoints.
    ///
    /// # For example:
    ///
    /// ```txt
    /// +-------+--------+-----+
    /// | Start | Middle | End |
    /// +-------+--------+-----+
    ///         ^        ^
    ///         before   after
    /// ```
    ///
    /// This will remove the `Middle` part of the result.
    ///
    /// ``` txt
    /// +-------+-----+
    /// | Start | End |
    /// +-------+-----+
    /// ```
    pub(crate) fn remove_middle(&mut self, before: ResultCheckpoint, after: ResultCheckpoint) {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        enum EventKind {
            Take,
            Error,
            Other,
        }

        assert!(before.event_index.0 <= after.event_index.0);
        assert!(before.emitted_error_count <= after.emitted_error_count);
        assert_eq!(before.event_index.1.is_some(), after.event_index.1.is_some());
        assert!(
            before.event_index.1.is_none_or(|x| { after.event_index.1.is_none_or(|y| x <= y) })
        );

        // remove the emitted errors
        self.emitted_erorrs.drain(before.emitted_error_count..after.emitted_error_count);

        if before.event_index.0 == after.event_index.0
            && let Some(event_index) = before.event_index.1
        {
            let middle_count = after.event_index.1.unwrap() - event_index;

            match &mut self.events[after.event_index.0 - 1] {
                Event::Take(count) | Event::Error(count) => {
                    *count -= middle_count;
                }

                Event::NewNode(_) | Event::FinishNode | Event::Inline(_) => {
                    unreachable!("should've been take or error event")
                }
            }
        } else if before.event_index.0 != after.event_index.0 {
            let last_before_event_kind = if let Some(before_starting_count) = before.event_index.1 {
                let (kind, count) = match &mut self.events[before.event_index.0 - 1] {
                    Event::Take(count) => (EventKind::Take, count),
                    Event::Error(count) => (EventKind::Error, count),
                    _ => unreachable!(
                        "should be a take or error event, but got {:?}",
                        self.events[before.event_index.0 - 1]
                    ),
                };

                *count = before_starting_count;

                kind
            } else {
                EventKind::Other
            };

            let drain_one_more_end = if let Some(after_starting_count) = after.event_index.1 {
                let (kind, count) = match &mut self.events[after.event_index.0 - 1] {
                    Event::Take(count) => (EventKind::Take, count),
                    Event::Error(count) => (EventKind::Error, count),
                    _ => unreachable!(
                        "should be a take or error event, but got {:?}",
                        self.events[after.event_index.0 - 1]
                    ),
                };

                if kind == last_before_event_kind {
                    let added = *count - after_starting_count;

                    match &mut self.events[before.event_index.0 - 1] {
                        Event::Take(count) | Event::Error(count) => {
                            *count += added;
                        }

                        Event::NewNode(_) | Event::FinishNode | Event::Inline(_) => unreachable!(
                            "should be a take or error event, but got {:?}",
                            self.events[before.event_index.0 - 1]
                        ),
                    }

                    // the last event of `before` and the last event of
                    // `after` have been merged, so we need to remove the
                    // last event of `after`
                    true
                } else {
                    *count -= after_starting_count;
                    false
                }
            } else {
                false
            };

            let end = after.event_index.0 + usize::from(drain_one_more_end);

            // remove the events in between
            self.events.drain(before.event_index.0..end);
        }
    }

    /// Takes any current error and move it to the emitted errors list.
    pub(crate) fn emit_error(&mut self) {
        let error = self.try_take_error().expect("should have an error");

        // the parser recovers from the error at the hole, so it no longer
        // tries what could be written in place of the hole
        if self.is_hole_at(error.at)
            && let Some(hole) = &mut self.hole
        {
            hole.emitted = true;
        }

        self.emitted_erorrs.push(error);
    }

    pub(crate) fn try_take_error(&mut self) -> Option<UnexpectedSyntax> {
        // no error to take
        if self.current_error.expecteds.is_empty() {
            return None;
        }

        Some(UnexpectedSyntax {
            expecteds: std::mem::take(&mut self.current_error.expecteds),
            at: self.current_error.at,
            source_id: self.tree.source_id(),
        })
    }

    pub(crate) fn finalize<A: AbstractTree>(
        mut self,
        has_error: bool,
    ) -> (Option<A>, Vec<UnexpectedSyntax>) {
        assert!(!self.events.is_empty(), "No events to finalize");
        assert_eq!(self.branch_id(), ROOT_BRANCH_ID, "can only finalize the root branch");

        let take_error = has_error.then(|| self.try_take_error()).flatten();
        self.emitted_erorrs.extend(take_error);

        let mut events = FlattenEvent::new(self.events);
        let mut cursor = Cursor { branch_id: ROOT_BRANCH_ID, node_index: 0 };

        let first = events
            .next()
            .expect("should have a first event starting the node")
            .into_new_node()
            .expect("should be a new node event");

        assert_eq!(first.ast_type_id, A::STABLE_TYPE_ID);

        let tree =
            Self::finalize_ast_node(self.interner, self.tree, first, &mut events, &mut cursor);

        let tree = tree.map(|tree| {
            A::from_node(&concrete_tree::Node::Branch(self.interner.intern(tree)))
                .expect("should be able to convert the tree to the AST")
        });

        (tree, self.emitted_erorrs)
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn finalize_ast_node(
        interner: &I,
        tree: &rayc_lexical::tree::Tree,
        ast_info: AstInfo,
        events: &mut impl Iterator<Item = Event>,
        cursor: &mut Cursor,
    ) -> Option<concrete_tree::Tree> {
        let mut nodes = Vec::new();

        // step into the fragment if needed and memorize the cursor position
        // after finish the fragment
        let finish_cursor = if let Some(step_into_fragment) = ast_info.step_into_fragment {
            assert!(
                tree[cursor.branch_id].nodes[cursor.node_index]
                    .as_branch()
                    .is_some_and(|x| *x == step_into_fragment.0),
                "mismatched step into fragment node"
            );

            let current_branch_id = cursor.branch_id;
            let current_node_index = cursor.node_index;

            cursor.node_index = 0;
            cursor.branch_id = step_into_fragment.0;

            // step pass the fragment
            Some(Cursor { branch_id: current_branch_id, node_index: current_node_index + 1 })
        } else {
            None
        };

        let branch = &tree[cursor.branch_id];
        let mut error_nodes = Vec::new();

        while let Some(event) = events.next() {
            let is_error = event.is_error();

            if !is_error && !error_nodes.is_empty() {
                // if there are error nodes, create an error node
                let error_node = concrete_tree::Node::Branch(
                    interner.intern(Tree::new(None, std::mem::take(&mut error_nodes))),
                );

                nodes.push(error_node);
            }

            match event {
                Event::NewNode(ast_info) => {
                    let Some(tree) =
                        Self::finalize_ast_node(interner, tree, ast_info, events, cursor)
                    else {
                        continue;
                    };

                    nodes.push(concrete_tree::Node::Branch(interner.intern(tree)));
                }

                Event::Take(take) => {
                    // eat the tokens from the branch
                    nodes.extend(branch.nodes[cursor.node_index..].iter().take(take).map(
                        |x| match x {
                            rayc_lexical::tree::Node::Leaf(token) => {
                                concrete_tree::Node::Leaf(token.clone())
                            }
                            rayc_lexical::tree::Node::Branch(id) => {
                                concrete_tree::Node::SkipFragment(*id, tree.source_id())
                            }
                        },
                    ));

                    cursor.node_index += take;
                }

                Event::Error(count) => {
                    // eat the tokens to be constructed as an error node
                    error_nodes.extend(branch.nodes[cursor.node_index..].iter().take(count).map(
                        |x| match x {
                            rayc_lexical::tree::Node::Leaf(token) => {
                                concrete_tree::Node::Leaf(token.clone())
                            }
                            rayc_lexical::tree::Node::Branch(id) => {
                                concrete_tree::Node::SkipFragment(*id, tree.source_id())
                            }
                        },
                    ));

                    cursor.node_index += count;
                }

                Event::FinishNode => {
                    if let Some(finish_cursor) = finish_cursor {
                        // pre-maturely stepping out, create error node
                        if cursor.node_index < branch.nodes.len() {
                            let errors = branch.nodes[cursor.node_index..]
                                .iter()
                                .map(|x| match x {
                                    rayc_lexical::tree::Node::Leaf(token) => {
                                        concrete_tree::Node::Leaf(token.clone())
                                    }
                                    rayc_lexical::tree::Node::Branch(id) => {
                                        concrete_tree::Node::SkipFragment(*id, tree.source_id())
                                    }
                                })
                                .collect();

                            let error_node = concrete_tree::Node::Branch(
                                interner.intern(Tree::new(None, errors)),
                            );

                            nodes.push(error_node);
                        }

                        *cursor = finish_cursor;
                    }

                    assert!(error_nodes.is_empty());

                    // done with the current node, pop the stack
                    // if node has no tokens, return None
                    return (finish_cursor.is_some() || !nodes.is_empty())
                        .then_some(concrete_tree::Tree::new(Some(ast_info), nodes));
                }

                Event::Inline(_) => {
                    unreachable!("should've been flattend")
                }
            }
        }

        panic!("missing finish node event")
    }
}

/// The result of parsing operations. Instead of parsing the tree structure
/// directly in each parsing operation, the state machine will keep track of
/// the events that will be used to build the syntax tree at the end of
/// parsing operations.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, EnumAsInner)]
pub enum Event {
    /// Start a new node with the given [`AstInfo`] and push it onto the
    /// stack. If [`AstInfo::step_into_fragment`] present, the parser shall
    /// step into the fragment as well.
    NewNode(AstInfo),

    /// Take token to the top-most node in the stack.
    Take(usize),

    /// Constructs an error node with the given number of tokens.
    Error(usize),

    /// Pop the top-most node in the stack and creates a new node with the
    /// popped [`AstInfo`]. If the [`AstInfo::step_into_fragment`] present, the
    /// parser shall step into the fragment as well and, if there still tokens
    /// left in the stepping out fragment, the leftover tokens will be grouped
    /// into a new error node and is attached to the popped node.
    FinishNode,

    /// Just inlines the list of events into the current event list.
    Inline(Vec<Self>),
}

struct FlattenEvent {
    poll: Vec<Event>,
}

impl FlattenEvent {
    fn new(mut events: Vec<Event>) -> Self {
        events.reverse();
        Self { poll: events }
    }
}

impl Iterator for FlattenEvent {
    type Item = Event;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.poll.pop()? {
                Event::Inline(mut events) => {
                    events.reverse();

                    self.poll.append(&mut events);
                }

                event => {
                    // if the event is not an inline event, return it
                    return Some(event);
                }
            }
        }
    }
}
