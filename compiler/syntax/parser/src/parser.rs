//! Contains the [`Parser`] trait and various combinators.
use std::marker::PhantomData;

use rayc_lexical::{token, tree::RelativeLocation};
use rayc_qbice::Interner;

use crate::{
    abstract_tree::AbstractTree,
    expect::{self, Expect},
    output::{Multiple, One, Output},
    state::{Cursor, State},
};

/// A struct returned
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Unexpected;

/// Represents a parser that manipulates the state machine and produces an
/// syntax tree.
pub trait Parser<I: Interner> {
    /// Starts the parsing process.
    fn parse(&self, state: &mut State<'_, '_, I>) -> Result<(), Unexpected>;
}

/// A convenience trait for various parser combinators.
pub trait ParserExt {
    /// Optionally parse the given parser, if successful, the result of the
    /// parsing will be used, otherwise, skip this parser.
    ///
    /// Grammatically, this is equivalent to `self?`.
    fn optional(self) -> Optional<Self>
    where
        Self: Sized,
    {
        Optional(self)
    }

    /// Parses the given parser, or reports why it failed and continues with
    /// what it parsed, so that the node being parsed is kept with this part
    /// missing or incomplete.
    ///
    /// It must follow a token that already commits to the node, e.g. the
    /// member after the `.` of a postfix operator, which is still missing
    /// while the user types. A recoverable parser always succeeds, so
    /// repeating one that consumes nothing never ends.
    fn recoverable(self) -> Recoverable<Self>
    where
        Self: Sized,
    {
        Recoverable(self)
    }

    /// Like [`ParserExt::recoverable`], except that it does not recover when
    /// the next token satisfies `stop`: it then fails as the plain parser
    /// does, so that an enclosing parser can stop before that token.
    ///
    /// The dangling `.` of a path recovers this way, while a `.` followed by
    /// a tuple index or a place operator is left to the postfix operator of
    /// an expression.
    fn recoverable_unless<F>(self, stop: F) -> RecoverableUnless<Self, F>
    where
        Self: Sized,
        F: Fn(&token::Kind<RelativeLocation>) -> bool,
    {
        RecoverableUnless { parser: self, stop }
    }

    /// Repeats the given parser until it fails, creating a list (zero or more)
    /// of the successful trees.
    ///
    /// Grammatically, this is equivalent to `self*`.
    fn repeat(self) -> Repeat<Self>
    where
        Self: Sized,
    {
        Repeat(self)
    }

    /// Repeats this parser under the condition that in each iteration, the
    /// `commit` parser succeedds. Once the commit succeeds, the main parser
    /// should be successful as well.
    fn repeat_with_commit<C>(self, commit: C) -> RepeatWithCommit<C, Self>
    where
        Self: Sized,
    {
        RepeatWithCommit { commit, parser: self }
    }

    /// Repeats the given parser until all of the tokens are consumed in the
    /// branch.
    ///
    /// In case of failure, the parser will try parsing the next valid sequence.
    /// and so on.
    ///
    /// Grammatically, this is equivalent to `self*`.
    fn repeat_all(self) -> RepeatAll<Self>
    where
        Self: Sized,
    {
        RepeatAll(self)
    }

    /// Commits to parsing the `self` parser if the `commit` parser is
    /// successful.
    ///
    /// This is similar to `optional`, but the `commit` parser is used to
    /// determine whether to parse the main parser or not.
    ///
    /// Once the `commit` parser is successful, the main parser must be
    /// successful as well.
    fn commit_if<C>(self, commit: C) -> CommitIf<C, Self>
    where
        Self: Sized,
    {
        CommitIf { commit, parser: self }
    }

    /// Checks whether this parser succeeds at the current position without
    /// consuming any token or producing any tree.
    ///
    /// This is useful as the `commit` parser of [`ParserExt::commit_if`] when
    /// the committing token belongs to the main parser's tree.
    fn lookahead(self) -> Lookahead<Self>
    where
        Self: Sized,
    {
        Lookahead(self)
    }

    /// Parses `self`, then fails if `after` would succeed next, so that a
    /// longer alternative of a choice can take over.
    fn not_followed_by<A>(self, after: A) -> NotFollowedBy<Self, A>
    where
        Self: Sized,
    {
        NotFollowedBy { parser: self, after }
    }

    /// Repeats the `self` parser withe a `separator` parser in between. The
    /// parser will be ran until all of the tokens are consumed in the
    /// branch.
    ///
    /// This parser allows trailing separators
    ///
    /// Grammatically, this is equivalent to `(self (separator self)*)?`.
    fn repeat_all_with_separator<S>(self, separator: S) -> RepeatAllWithSeparator<Self, S>
    where
        Self: Sized,
    {
        RepeatAllWithSeparator(self, separator)
    }

    /// Repeats the `self` parser with a `separator` parser in between. The
    /// parser will be ran until it fails. The parser will not allow trailing
    /// separators.
    ///
    /// Grammatically, this is equivalent to `(self (separator self)+)?`.
    fn repeat_with_separator<S>(self, separator: S) -> RepeatWithSeparator<Self, S>
    where
        Self: Sized,
    {
        RepeatWithSeparator(self, separator)
    }

    /// Repeats the `self` parser with a `separator` parser in between until a
    /// `terminator` parser succeeds. The terminator is consumed and is not
    /// included in the output.
    ///
    /// If at least one item is parsed, this parser permits either a trailing
    /// separator at the end of the current branch or a terminator, but not
    /// both. Neither trailing token is accepted when there are no items.
    ///
    /// Grammatically, this is equivalent to
    /// `(self (separator self)* (separator | terminator)?)?`.
    fn repeat_with_separator_and_terminator<S, E>(
        self,
        separator: S,
        terminator: E,
    ) -> RepeatWithSeparatorAndTerminator<Self, S, E>
    where
        Self: Sized,
    {
        RepeatWithSeparatorAndTerminator(self, separator, terminator)
    }

    /// Similar to [`Parser::repeat_with_separator`], but requires at least one
    /// successful parse of the `self` parser.
    ///
    /// Grammatically, this is equivalent to `self (separator self)*`.
    fn repeat_with_separator_at_least_once<S>(
        self,
        separator: S,
    ) -> RepeatWithSeparatorAtLeastOnce<Self, S>
    where
        Self: Sized,
    {
        RepeatWithSeparatorAtLeastOnce(self, separator)
    }

    /// Similar to [`Parser::repeat`], but requires at least one successful
    /// parse of the `self` parser.
    ///
    /// Grammatically, this is equivalent to `self+`.
    fn repeat_at_least_once(self) -> RepeatAtLeastOnce<Self>
    where
        Self: Sized,
    {
        RepeatAtLeastOnce(self)
    }

    /// Makes the new line significant for the parser and then invokes the
    /// parser. After the parser is invoked and if there's still tokens left in
    /// the branch, expects a new line token.
    fn line(self) -> Line<Self>
    where
        Self: Sized,
    {
        Line(self)
    }

    /// Sets the new line significance for the parser and then invokes the
    /// parser.
    fn new_line_significant(self, significant: bool) -> NewLineSignificant<Self>
    where
        Self: Sized,
    {
        NewLineSignificant(self, significant)
    }
}

impl<T> ParserExt for T {}

impl<I: Interner, F: for<'x, 'y> Fn(&mut State<'x, 'y, I>) -> Result<(), Unexpected>> Parser<I>
    for F
{
    fn parse(&self, state_machine: &mut State<'_, '_, I>) -> Result<(), Unexpected> {
        self(state_machine)
    }
}

macro_rules! expect_impl_parser {
    { $(~$inner:ident)? $name:ty $({$generic_param:ident : $($bound:tt)* })? } => {
        impl <I: Interner, $( $generic_param : $($bound)*)? > Parser<I> for $name {
            fn parse(&self, state: &mut State<'_, '_, I>) -> Result<(), Unexpected> {
                expect_impl_parser! { #self #state $(#$inner)?}
            }
        }
    };

    { #$self:ident #$state:ident } => {
        expect_impl_parser! { !$state !$self }
    };

    { #$self:ident #$state:ident #$inner:ident } => {
        $state.set_new_line_significant(
            false,
            |$inner| {
                expect_impl_parser! { !$inner !$self }
            }
        )
    };

    { !$state:ident !$self:ident } => {
        let current_index = $state.cursor().node_index;

        let Some((node, node_index)) = $state.peek() else {
            // end of the stream
            $state.add_error(std::iter::once((*$self).into()), Cursor {
                branch_id: $state.branch_id(),
                node_index: $state.branch().nodes.len(),
            });
            return Err(Unexpected);
        };

        let Some(leaf) = node.as_leaf() else {
            // not a leaf
            $state.add_error(std::iter::once((*$self).into()), Cursor {
                branch_id: $state.branch_id(),
                node_index,
            });
            return Err(Unexpected);
        };

        if !$self.expect(leaf) {
            // the hole matches nothing, but tells what could be written in
            // its place
            if leaf.kind.is_hole() && $self.expect_position(leaf) {
                $state.add_hole_expected((*$self).into());
            }

            $state.add_error(std::iter::once((*$self).into()), Cursor {
                branch_id: $state.branch_id(),
                node_index,
            });
            return Err(Unexpected);
        }

        $state.eat_token((node_index - current_index) + 1);

        Ok(())
    }
}

// macro for implementing the Parser trait for all expect types
expect_impl_parser! {expect::Identifier}
expect_impl_parser! {expect::IdentifierValue}
expect_impl_parser! {expect::String}
expect_impl_parser! {expect::Character}
expect_impl_parser! {expect::Numeric}
expect_impl_parser! {expect::Punctuation}
expect_impl_parser! {expect::Keyword}
expect_impl_parser! {~inner_state expect::NewLine}
expect_impl_parser! {
    ~inner_state
    expect::NoPriorInsignificant<T>
    {T: Expect + Copy}
}

/// See [`ast`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Ast<T>(pub PhantomData<T>);

impl<I: Interner, T: AbstractTree> Parser<I> for Ast<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let (result, _) = state.start_node::<T>(|state| {
            let parser = T::parser();
            parser.parse(state)
        });

        match result {
            Some(Ok(())) => Ok(()),

            Some(Err(Unexpected)) | None => Err(Unexpected),
        }
    }
}

impl<T: AbstractTree> Output for Ast<T> {
    type Extract = One;
    type Output<'x> = T;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::from_node(node)
    }
}

/// Start parsing a node of the given AST type.
#[must_use]
pub const fn ast<A: AbstractTree>() -> Ast<A> { Ast(PhantomData) }

/// See [`ast_always_step_into_fragment`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct AstAlwaysStepIntoFragment<T>(pub PhantomData<T>);

/// If the give AST steps into a fragment, once the parser steps into the
/// fragment the parser will consider the parse successful even if the inner
/// parser fails.
#[must_use]
pub const fn ast_always_step_into_fragment<A: AbstractTree>() -> AstAlwaysStepIntoFragment<A> {
    AstAlwaysStepIntoFragment(PhantomData)
}

impl<I: Interner, T: AbstractTree> Parser<I> for AstAlwaysStepIntoFragment<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let (result, stepped_into) = state.start_node::<T>(|state| {
            let parser = T::parser();
            parser.parse(state)
        });

        match result {
            Some(Ok(())) => Ok(()),

            Some(Err(Unexpected)) | None => {
                // if we've stepped into a fragment, emit the error and count
                // as successful parse
                if stepped_into {
                    state.emit_error();

                    Ok(())
                } else {
                    Err(Unexpected)
                }
            }
        }
    }
}

impl<T: AbstractTree> Output for AstAlwaysStepIntoFragment<T> {
    type Extract = One;
    type Output<'x> = T;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::from_node(node)
    }
}

/// See [`Parser::optional`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Optional<T>(pub T);

impl<I: Interner, T: Parser<I>> Parser<I> for Optional<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let checkpoint = state.checkpoint();

        if self.0.parse(state) == Err(Unexpected) {
            state.restore(checkpoint);
        }

        Ok(())
    }
}

impl<T: Output> Output for Optional<T> {
    type Extract = One;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`ParserExt::recoverable`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Recoverable<T>(pub T);

impl<I: Interner, T: Parser<I>> Parser<I> for Recoverable<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        // keep what the failed parser consumed, since the node is committed
        // to, and report why it failed
        if self.0.parse(state) == Err(Unexpected) {
            state.emit_error();
        }

        Ok(())
    }
}

impl<T: Output> Output for Recoverable<T> {
    type Extract = One;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`ParserExt::recoverable_unless`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct RecoverableUnless<T, F> {
    /// The parser to recover from.
    pub parser: T,

    /// Tells whether the next token stops the parser from recovering.
    pub stop: F,
}

impl<I: Interner, T: Parser<I>, F: Fn(&token::Kind<RelativeLocation>) -> bool> Parser<I>
    for RecoverableUnless<T, F>
{
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let stops = state
            .peek()
            .and_then(|(node, _)| node.as_leaf())
            .is_some_and(|token| (self.stop)(token));

        let result = self.parser.parse(state);
        if stops {
            return result;
        }

        // keep what the failed parser consumed, as `Recoverable` does
        if result == Err(Unexpected) {
            state.emit_error();
        }

        Ok(())
    }
}

impl<T: Output, F> Output for RecoverableUnless<T, F> {
    type Extract = One;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.parser, node)
    }
}

/// See [`IntoChoice::into_choice`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Choice<T>(pub T);

/// A utility for converting tuple of parser into [`Choice`] parser.
pub trait IntoChoice {
    /// The result of converting to [`Choice`] parser.
    type Output;

    /// Converts a tuple of parsers into a [`Choice`] parser which will attempt
    /// to parse each of the parser one by one unitl it finds the first matching
    /// parser.
    fn into_choice(self) -> Self::Output;
}

macro_rules! implements_choice {
    () => {};

    ($head:ident $($rest:ident)*) => {
        implements_choice!($($rest)*);
        implements_choice!(~ $head $($rest)*);
    };

    (~ $head:ident $($rest:ident)+) => {
        impl<I: Interner, $head: Parser<I>, $($rest: Parser<I>),*> Parser<I>
            for Choice<($head, $($rest),*)> {

            #[allow(non_snake_case, unused_assignments)]
            fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
                let Choice(($head, $($rest),*)) = self;

                let starting_state = state.state_checkpoint();
                let starting_result = state.result_checkpoint();

                if $head.parse(state) == Ok(()) {
                    return Ok(());
                }

                let mut most_eaten_token_state = state.state_checkpoint();
                let mut most_eaten_tokens = state.node_index()
                    - starting_state.node_index();

                $(
                    state.restore_state(starting_state);
                    let alternative_checkpoint = state.checkpoint();

                    if $rest.parse(state) == Ok(()) {
                        // remove the previous furthest result
                        state.remove_middle(
                            starting_result,
                            alternative_checkpoint.result,
                        );
                        return Ok(());
                    }

                    let alternative_eaten = state.node_index()
                        - alternative_checkpoint.state.node_index();

                    // this new alternative is better than the previous one,
                    // so remove the previous one
                    if alternative_eaten > most_eaten_tokens {
                        state.remove_middle(
                            starting_result,
                            alternative_checkpoint.result,
                        );

                        most_eaten_tokens = alternative_eaten;
                        most_eaten_token_state = state.state_checkpoint();
                    } else {
                        state.restore_result(
                            alternative_checkpoint.result
                        );
                    }
                )*

                // if we reach here, it means that all the alternatives
                // failed, so we need to restore the state to the furthest
                // alternative
                state.restore_state(most_eaten_token_state);

                Err(Unexpected)
            }
        }

        impl<
            $head: Output<Extract = One>,
            $($rest: for<'x> Output<
                Extract = One,
                Output<'x> = $head::Output<'x>
            >),*> Output
            for Choice<($head, $($rest),*)>
        {
            type Extract = $head::Extract;
            type Output<'x> = $head::Output<'x>;

            #[allow(non_snake_case)]
            fn output<'a>(
                &self,
                node: &'a crate::concrete_tree::Node,
            ) -> Option<Self::Output<'a>> {
                let Choice(($head, $($rest),*)) = self;

                if let Some(output) = $head.output(node) {
                    return Some(output)
                }

                $(
                    if let Some(output) = $rest.output(node) {
                        return Some(output)
                    }
                )*

                None
            }
        }

        impl<$head, $($rest),*>
            IntoChoice for ($head, $($rest),*) {
            type Output = Choice<Self>;

            fn into_choice(self) -> Choice<Self> {
                Choice(self)
            }
        }
    };

    (~ $head:ident) => {
        impl<I: Interner, $head: Parser<I>> Parser<I> for Choice<($head,)> {
            fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
                self.0.0.parse(state)
            }
        }

        impl<$head: Output<Extract = One>> Output for Choice<($head,)> {
            type Extract = $head::Extract;
            type Output<'x> = $head::Output<'x>;

            #[allow(non_snake_case)]
            fn output<'a>(
                &self,
                node: &'a crate::concrete_tree::Node,
            ) -> Option<Self::Output<'a>> {
                self.0.0.output(node)
            }
        }

        impl<$head> IntoChoice for Choice<($head,)> {
            type Output = Choice<Self>;

            fn into_choice(self) -> Self::Output {
                Choice(self)
            }
        }
    };
}

implements_choice!(
    A B C D E F G H Ix J K L M N O P Q R S T U V W X Y Z
    A1 B1 C1 D1 E1 F1 G1 H1 I1 J1 K1 L1 M1 N1 O1 P1 Q1 R1 S1 T1 U1 V1 W1 X1 Y1
    Z1
);

/// See [`Parser::repeat_with_commit`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeatWithCommit<C, T> {
    /// The commit parser. This parser is used in each iteration to determine
    /// whether to continue parsing or not.
    pub commit: C,

    /// The main parser to be used in each iteration af
    pub parser: T,
}

impl<I: Interner, C: Parser<I>, T: Parser<I>> Parser<I> for RepeatWithCommit<C, T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let mut checkpoint = state.checkpoint();

        loop {
            if self.commit.parse(state) == Ok(()) {
                // successfully parsed the commit, so parse the main parser.
                // the main parser should succeed after a commit
                self.parser.parse(state)?;

                // checkpoint for the next iteration
                checkpoint = state.checkpoint();
            } else {
                // failed to parse the commit, so stop parsing
                state.restore(checkpoint);
                break;
            }
        }

        Ok(())
    }
}

impl<C, T: Output<Extract = One>> Output for RepeatWithCommit<C, T> {
    type Extract = Multiple;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.parser, node)
    }
}

/// See [`Parser::repeat`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Repeat<T>(pub T);

impl<I: Interner, T: Parser<I>> Parser<I> for Repeat<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let mut checkpoint = state.checkpoint();

        loop {
            if self.0.parse(state) == Ok(()) {
                checkpoint = state.checkpoint();
            } else {
                state.restore(checkpoint);
                break;
            }
        }

        Ok(())
    }
}

impl<T: Output<Extract = One>> Output for Repeat<T> {
    type Extract = Multiple;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`Parser::repeat_at_least_once`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeatAtLeastOnce<T>(pub T);

impl<I: Interner, T: Parser<I>> Parser<I> for RepeatAtLeastOnce<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        self.0.parse(state)?;

        let mut checkpoint = state.checkpoint();
        while self.0.parse(state) == Ok(()) {
            checkpoint = state.checkpoint();
        }
        state.restore(checkpoint);

        Ok(())
    }
}

impl<T: Output<Extract = One>> Output for RepeatAtLeastOnce<T> {
    type Extract = Multiple;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`Parser::repeat_with_separator`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeatWithSeparator<T, S>(pub T, pub S);

impl<I: Interner, T: Parser<I>, S: Parser<I>> Parser<I> for RepeatWithSeparator<T, S> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let mut checkpoint = state.checkpoint();
        let mut expect_separator = false;

        loop {
            if expect_separator && self.1.parse(state) == Err(Unexpected) {
                state.restore(checkpoint);
                break;
            }

            if self.0.parse(state) == Ok(()) {
                // if the parser is successful, continue parsing
                // and set the checkpoint
                expect_separator = true;
                checkpoint = state.checkpoint();
            } else {
                if !expect_separator {
                    state.restore(checkpoint);
                }

                break;
            }
        }

        Ok(())
    }
}

impl<T: Output<Extract = One>, S> Output for RepeatWithSeparator<T, S> {
    type Extract = Multiple;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`ParserExt::repeat_with_separator_and_terminator`] for more
/// information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeatWithSeparatorAndTerminator<T, S, E>(pub T, pub S, pub E);

impl<I: Interner, T: Parser<I>, S: Parser<I>, E: Parser<I>> Parser<I>
    for RepeatWithSeparatorAndTerminator<T, S, E>
{
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let starting_checkpoint = state.checkpoint();
        if self.0.parse(state) == Err(Unexpected) {
            state.restore(starting_checkpoint);
            return Ok(());
        }

        loop {
            // A terminator ends the repetition without becoming part of its
            // output.
            let after_item = state.checkpoint();
            if self.2.parse(state) == Ok(()) {
                return Ok(());
            }
            state.restore(after_item);

            // Reaching the end after an item is the ordinary unterminated case.
            if state.peek().is_none() {
                return Ok(());
            }

            self.1.parse(state)?;

            // A separator is trailing only when it exhausts the branch.
            if state.peek().is_none() {
                return Ok(());
            }

            self.0.parse(state)?;
        }
    }
}

impl<T: Output<Extract = One>, S, E> Output for RepeatWithSeparatorAndTerminator<T, S, E> {
    type Extract = Multiple;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`Parser::repeat_with_separator_at_least_once`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeatWithSeparatorAtLeastOnce<T, S>(pub T, pub S);

impl<I: Interner, T: Parser<I>, S: Parser<I>> Parser<I> for RepeatWithSeparatorAtLeastOnce<T, S> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        if self.0.parse(state) == Err(Unexpected) {
            return Err(Unexpected);
        }

        let mut checkpoint = state.checkpoint();
        loop {
            if self.1.parse(state) == Err(Unexpected) {
                state.restore(checkpoint);
                break;
            }

            self.0.parse(state)?;

            checkpoint = state.checkpoint();
        }

        Ok(())
    }
}

impl<T: Output<Extract = One>, S> Output for RepeatWithSeparatorAtLeastOnce<T, S> {
    type Extract = Multiple;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`Parser::repeat_all`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeatAll<T>(pub T);

impl<I: Interner, T: Parser<I>> Parser<I> for RepeatAll<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        while state.peek().is_some() {
            let Err(Unexpected) = self.0.parse(state) else {
                // if the parser is successful, continue parsing
                continue;
            };

            state.emit_error();

            while state.peek().is_some() {
                let checkpoint = state.checkpoint();

                // try to parse the next token
                if self.0.parse(state) == Ok(()) {
                    // break out and continue parsing the next element
                    break;
                }

                // if failed, restore the checkpoint
                state.restore(checkpoint);
                state.eat_error(1);
            }
        }

        Ok(())
    }
}

impl<T: Output<Extract = One>> Output for RepeatAll<T> {
    type Extract = Multiple;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`Parser::repeat_all_with_separator`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeatAllWithSeparator<T, S>(pub T, pub S);

impl<I: Interner, T: Parser<I>, S: Parser<I>> Parser<I> for RepeatAllWithSeparator<T, S> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        fn parse_with_separator<I: Interner, T: Parser<I>, S: Parser<I>>(
            repeat: &RepeatAllWithSeparator<T, S>,
            state: &mut State<I>,
            expect_separator: bool,
        ) -> Result<(), Unexpected> {
            if expect_separator {
                repeat.1.parse(state)?;
            }

            if state.peek().is_some() {
                repeat.0.parse(state)
            } else {
                // no more tokens to parse, the last separator was a trailing
                // separator
                Ok(())
            }
        }

        let mut expect_separator = false;

        while state.peek().is_some() {
            let Err(Unexpected) = parse_with_separator(self, state, expect_separator) else {
                expect_separator = true;

                // if the parser is successful, continue parsing
                continue;
            };

            state.emit_error();

            while state.peek().is_some() {
                let checkpoint = state.checkpoint();

                // try to parse the next token
                if self.1.parse(state) == Ok(()) {
                    // break out and continue parsing the next element
                    expect_separator = false;
                    break;
                }

                // if failed, restore the checkpoint
                state.restore(checkpoint);
                state.eat_error(1);
            }
        }

        Ok(())
    }
}

impl<T: Output<Extract = One>, S> Output for RepeatAllWithSeparator<T, S> {
    type Extract = Multiple;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [ `Parser::line`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Line<T>(pub T);

impl<I: Interner, T: Parser<I>> Parser<I> for Line<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        // skip new line
        if let Some((_, peeked_node_index)) = state.peek() {
            state.eat_token(peeked_node_index - state.node_index());
        }

        let mut result = state.set_new_line_significant(true, |state| self.0.parse(state));

        let current = state.peek_no_skip();

        // it must end on a new line or just end of the branch
        if let Some((node, index)) = current {
            let is_new_line = node.as_leaf().is_some_and(|x| x.kind.is_new_line());

            // not new line, report error (if must), and find the nearest new
            // line
            if !is_new_line {
                // report error
                if result.is_ok() {
                    state.add_error(std::iter::once(expect::NewLine.into()), Cursor {
                        branch_id: state.branch_id(),
                        node_index: index,
                    });

                    // mark as errornous
                    result = Err(Unexpected);
                }

                state.eat_error(1);

                // find nearest new line
                while let Some((node, _)) = state.peek_no_skip() {
                    let is_new_line = node.as_leaf().is_some_and(|x| x.kind.is_new_line());

                    if is_new_line {
                        break;
                    }

                    // eat as error and continue finding new line
                    state.eat_error(1);
                }
            }

            // should've been skipped to new line or stop at new line
            if let Some((node, _)) = state.peek_no_skip() {
                assert!(node.as_leaf().is_some_and(|x| x.kind.is_new_line()));

                state.eat_token(1);
            }
        }

        result
    }
}

impl<T: Output> Output for Line<T> {
    type Extract = T::Extract;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`Parser::new_line_significant`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NewLineSignificant<T>(pub T, pub bool);

impl<I: Interner, T: Parser<I>> Parser<I> for NewLineSignificant<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        state.set_new_line_significant(self.1, |state| self.0.parse(state))
    }
}

impl<T: Output> Output for NewLineSignificant<T> {
    type Extract = T::Extract;
    type Output<'a> = T::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        T::output(&self.0, node)
    }
}

/// See [`ParserExt::lookahead`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Lookahead<T>(pub T);

impl<I: Interner, T: Parser<I>> Parser<I> for Lookahead<T> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let checkpoint = state.checkpoint();
        let result = self.0.parse(state);
        state.restore(checkpoint);

        result
    }
}

/// See [`Parser::commit_if`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]

pub struct CommitIf<C, P> {
    /// The commit parser that determines whether to continue with the
    /// [`Self::parser`] or not.
    pub commit: C,

    /// The main parser to be used if the [`Self::commit`] parser is
    /// successful.
    pub parser: P,
}

impl<I: Interner, C: Parser<I>, P: Parser<I>> Parser<I> for CommitIf<C, P> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        let checkpoint = state.checkpoint();

        if self.commit.parse(state) == Ok(()) {
            self.parser.parse(state)
        } else {
            state.restore(checkpoint);
            Ok(())
        }
    }
}

impl<C, P: Output<Extract = One>> Output for CommitIf<C, P> {
    type Extract = One;
    type Output<'a> = P::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        P::output(&self.parser, node)
    }
}

/// See [`ParserExt::not_followed_by`] for more information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotFollowedBy<P, A> {
    /// The parser whose tree is produced.
    pub parser: P,

    /// The parser that must fail after [`Self::parser`].
    pub after: A,
}

impl<I: Interner, P: Parser<I>, A: Parser<I>> Parser<I> for NotFollowedBy<P, A> {
    fn parse(&self, state: &mut State<I>) -> Result<(), Unexpected> {
        self.parser.parse(state)?;

        let checkpoint = state.checkpoint();
        let followed = self.after.parse(state).is_ok();
        state.restore(checkpoint);

        if followed { Err(Unexpected) } else { Ok(()) }
    }
}

impl<P: Output<Extract = One>, A> Output for NotFollowedBy<P, A> {
    type Extract = One;
    type Output<'a> = P::Output<'a>;

    fn output<'a>(&self, node: &'a crate::concrete_tree::Node) -> Option<Self::Output<'a>> {
        P::output(&self.parser, node)
    }
}

#[cfg(test)]
mod test;
