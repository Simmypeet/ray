use qbice::{Decode, Encode, StableHash};
use rayc_lexical::tree::DelimiterKind;
use rayc_parser::{
    abstract_tree,
    expect::{self, Ext, Fragment},
    parser::{ParserExt, ast},
};

use crate::{
    Identifier, Keyword, Numeric, Passable, Punctuation, String as StringToken,
    path::{Path, PathSegment},
    pattern::Pattern,
    statement::Block,
    r#type::Arrow,
};

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    #{fragment = Fragment::Delimited(DelimiterKind::Parenthesis)}
    pub struct HandlerParameterList {
        pub parameters: #[multi] Pattern = ast::<Pattern>()
            .repeat_all_with_separator(',')
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct HandlerOperation {
        pub def_keyword: Keyword = expect::Keyword::Def,
        pub name: Identifier = expect::Identifier,
        pub parameter_list: HandlerParameterList = ast::<HandlerParameterList>(),
        pub block: Block = ast::<Block>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    #{fragment = Fragment::Indentation}
    pub struct HandlerBody {
        pub operations: #[multi] HandlerOperation = ast::<HandlerOperation>().line().repeat_all()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct RunWith {
        pub run_keyword: Keyword = expect::Keyword::Run,
        pub block: Block = ast::<Block>(),
        pub with_keyword: Keyword = expect::Keyword::With.new_line_significant(false),
        pub effect: Path = ast::<Path>(),
        pub handler_body: HandlerBody = ast::<HandlerBody>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    /// Names the continuation of the rest of the coroutine in an operation
    /// clause: `resume k`.
    pub struct HandleResume {
        pub resume_keyword: Keyword = expect::Keyword::Resume,
        pub pattern: Pattern = ast::<Pattern>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    /// Runs when the coroutine performs the named operation:
    /// `Effect.operation(parameters) resume k: ...`.
    ///
    /// The operation is written as it is performed, and the parameters are
    /// those of the operation. A clause without `resume` does not name the
    /// continuation, which is then dropped with the clause.
    pub struct HandleOperationClause {
        pub operation: Path = ast::<Path>(),
        pub parameter_list: HandlerParameterList = ast::<HandlerParameterList>(),
        pub resume: HandleResume = ast::<HandleResume>().optional(),
        pub arm: Arm = ast::<Arm>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    /// Runs when the coroutine completes: `return x: ...` binds the value it
    /// returned, and `return: ...` ignores it.
    pub struct HandleReturnClause {
        pub return_keyword: Keyword = expect::Keyword::Return,
        pub pattern: Pattern = ast::<Pattern>().optional(),
        pub arm: Arm = ast::<Arm>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    /// A clause of a `handle`. The clauses are branches of the enclosing
    /// function, like the arms of an `if`, and not functions.
    pub enum HandleClause {
        Return(HandleReturnClause = ast::<HandleReturnClause>()),
        Operation(HandleOperationClause = ast::<HandleOperationClause>()),
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    #{fragment = Fragment::Indentation}
    pub struct HandleClauses {
        pub clauses: #[multi] HandleClause = ast::<HandleClause>().line().repeat_all()
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    /// Resumes a coroutine and branches on how it stops:
    ///
    /// ```text
    /// handle continuation(value):
    ///     Effect.operation(parameters) resume k: ...
    ///     return x: ...
    /// ```
    ///
    /// The operand is the call that resumes the continuation, or a `coro`
    /// expression, whose coroutine is started; this is checked once it is
    /// bound.
    pub struct Handle {
        pub handle_keyword: Keyword = expect::Keyword::Handle,
        pub operand: Postfix = ast::<Postfix>(),
        pub clauses: HandleClauses = ast::<HandleClauses>().optional(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode
    )]
    #{fragment = Fragment::Delimited(DelimiterKind::Parenthesis)}
    pub struct ClosureParameterList {
        pub parameters: #[multi] Pattern = ast::<Pattern>()
            .repeat_all_with_separator(',')
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode
    )]
    pub struct Closure {
        pub parameter_list: ClosureParameterList = ast::<ClosureParameterList>(),
        pub arrow: Arrow = ast::<Arrow>(),
        pub body: Expression = ast::<Expression>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct Equal {
        pub first: Punctuation = '=',
        pub second: Punctuation = '='.no_prior_insignificant()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct NotEqual {
        pub exclamation: Punctuation = '!',
        pub equals: Punctuation = '='.no_prior_insignificant()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct LessEqual {
        pub less_than: Punctuation = '<',
        pub equals: Punctuation = '='.no_prior_insignificant()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct GreaterEqual {
        pub greater_than: Punctuation = '>',
        pub equals: Punctuation = '='.no_prior_insignificant()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct Binary {
        pub postfix: Postfix = ast::<Postfix>(),
        pub subsequent: #[multi] BinarySubsequent = ast::<BinarySubsequent>()
            .repeat()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct BinarySubsequent {
        pub operator: BinaryOperator = ast::<BinaryOperator>(),
        pub postfix: Postfix = ast::<Postfix>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub enum BinaryOperator {
        Equal(Equal = ast::<Equal>()),
        NotEqual(NotEqual = ast::<NotEqual>()),
        LessEqual(LessEqual = ast::<LessEqual>()),
        GreaterEqual(GreaterEqual = ast::<GreaterEqual>()),
        Less(Punctuation = '<'),
        Greater(Punctuation = '>'),
        Assign(Punctuation = '='),
        Plus(Punctuation = '+'),
        Minus(Punctuation = '-'),
        Multiply(Punctuation = '*'),
        Divide(Punctuation = '/'),
        And(Keyword = expect::Keyword::And),
        Or(Keyword = expect::Keyword::Or),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub enum Literal {
        Boolean(Boolean = ast::<Boolean>()),
        Numeric(NumericLiteral = ast::<NumericLiteral>()),
        String(StringToken = expect::String)
    }
}

// The suffix must follow the digits directly: `23i8` is a suffixed literal,
// while `23 i8` is not. `isize` and `usize` are keywords, whereas the other
// suffixes are plain identifiers.
abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub enum NumericSuffix {
        I8(Identifier = expect::IdentifierValue::I8.no_prior_insignificant()),
        I16(Identifier = expect::IdentifierValue::I16.no_prior_insignificant()),
        I32(Identifier = expect::IdentifierValue::I32.no_prior_insignificant()),
        I64(Identifier = expect::IdentifierValue::I64.no_prior_insignificant()),
        Isize(Keyword = expect::Keyword::Isize.no_prior_insignificant()),
        U8(Identifier = expect::IdentifierValue::U8.no_prior_insignificant()),
        U16(Identifier = expect::IdentifierValue::U16.no_prior_insignificant()),
        U32(Identifier = expect::IdentifierValue::U32.no_prior_insignificant()),
        U64(Identifier = expect::IdentifierValue::U64.no_prior_insignificant()),
        Usize(Keyword = expect::Keyword::Usize.no_prior_insignificant()),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct NumericLiteral {
        pub numeric: Numeric = expect::Numeric,
        pub suffix: NumericSuffix = ast::<NumericSuffix>().optional()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// Moves out of the operand, even when its type is `Copy`.
    pub struct Move {
        pub move_keyword: Keyword = expect::Keyword::Move,
        pub operand: Postfix = ast::<Postfix>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// Suspends the call in the operand before it runs, and gives back a
    /// continuation for it. The operand has to be a call, which is checked
    /// once it is bound.
    pub struct Coro {
        pub coro_keyword: Keyword = expect::Keyword::Coro,
        pub operand: Postfix = ast::<Postfix>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct Panic {
        pub panic_keyword: Keyword = expect::Keyword::Panic,
        pub message: StringToken = expect::String.optional()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// A typed hole `?name`: a value of any type that panics when evaluated.
    pub struct Hole {
        pub question_mark: Punctuation = '?',
        pub name: Identifier = expect::Identifier.no_prior_insignificant()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub enum Leaf {
        Move(Move = ast::<Move>()),
        Coro(Coro = ast::<Coro>()),
        Panic(Panic = ast::<Panic>()),
        Hole(Hole = ast::<Hole>()),
        StructInitialization(StructInitialization = ast::<StructInitialization>()),
        DirectCall(DirectCall = ast::<DirectCall>()),
        // a local, a variant such as `Option.None`, or a local followed by
        // field accesses: the binder tells them apart
        Path(Path = ast::<Path>()),
        Literal(Literal = ast::<Literal>()),
        Parenthesized(Parenthesized = ast::<Parenthesized>()),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// The `&` or `&mut` of a [`PlaceOperators`], which borrows the operand.
    pub struct RefOf {
        pub ampersand: Punctuation = '&'.no_prior_insignificant(),
        pub mut_keyword: Keyword = expect::Keyword::Mut.optional(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// The `*` of a [`PlaceOperators`], which dereferences the operand.
    pub struct Deref {
        pub asterisk: Punctuation = '*'.no_prior_insignificant(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// A single operator of a [`PlaceOperators`].
    pub enum PlaceOperator {
        RefOf(RefOf = ast::<RefOf>()),
        Deref(Deref = ast::<Deref>()),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// The run of `*`, `&` and `&mut` after a `.`, such as `.*`, `.**` or
    /// `.*&mut`, applied to the operand from left to right.
    ///
    /// Every operator after the first directly follows the one before it, so
    /// that `x.* * y` is still a multiplication.
    pub struct PlaceOperators {
        pub operators: #[multi] PlaceOperator = ast::<PlaceOperator>()
            .repeat_at_least_once()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub enum PostfixOperator {
        Call(Call = ast::<Call>()),
        // tried before `Dot`, which would take the name as a field
        MethodCall(MethodCall = ast::<MethodCall>()),
        Dot(DotPostfix = ast::<DotPostfix>())
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// `.name[arguments](arguments)`, which calls a method of the receiver.
    pub struct MethodCall {
        pub dot: Punctuation = '.',
        pub segment: PathSegment = ast::<PathSegment>(),
        pub call: Call = ast::<Call>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// A `.` and the member after it, such as `.x`, `.0`, `.&` or `.**`.
    pub struct DotPostfix {
        pub dot: Punctuation = '.',
        // a dangling `.` is kept without a member, so that the member after it
        // can be completed
        pub member: DotMember = ast::<DotMember>().recoverable(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// What follows the `.` of a [`DotPostfix`].
    pub enum DotMember {
        PlaceOperators(PlaceOperators = ast::<PlaceOperators>()),
        TupleIndex(TupleIndex = ast::<TupleIndex>()),
        FieldAccess(FieldAccess = ast::<FieldAccess>())
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// The index after a `.`, which accesses an element of a tuple.
    pub struct TupleIndex {
        pub numeric: Numeric = expect::Numeric,
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    /// The name after a `.`, which accesses a field of a struct.
    pub struct FieldAccess {
        pub name: Identifier = expect::Identifier,
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct Postfix {
        pub leaf: Leaf = ast::<Leaf>(),
        pub postfixes: #[multi] PostfixOperator = ast::<PostfixOperator>()
            .repeat()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub enum Boolean {
        True(Keyword = expect::Keyword::True),
        False(Keyword = expect::Keyword::False),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct IfElseCondition {
        pub expression: Expression = ast::<Expression>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct ExpressionArm {
        pub colon: Punctuation = ':',
        pub expression: Expression = ast::<Expression>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub enum Arm {
        Block(Block = ast::<Block>()),
        Expression(ExpressionArm = ast::<ExpressionArm>()),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct IfElseElifArm {
        pub elif_keyword: Keyword = expect::Keyword::Elif.new_line_significant(false),
        pub condition: IfElseCondition = ast::<IfElseCondition>(),
        pub arm: Arm = ast::<Arm>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct IfElseElseArm {
        pub else_keyword: Keyword = expect::Keyword::Else.new_line_significant(false),
        pub arm: Arm = ast::<Arm>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct IfElse {
        pub if_keyword: Keyword = expect::Keyword::If,
        pub condition: IfElseCondition = ast::<IfElseCondition>(),
        pub then_arm: Arm = ast::<Arm>(),
        pub elif_arms: #[multi] IfElseElifArm = ast::<IfElseElifArm>().repeat(),
        pub else_arm: IfElseElseArm = ast::<IfElseElseArm>().optional(),
    }
}

// The arm is either an indented block, which has no value, or `: expression`,
// whose value is the value of the whole `unsafe`.
abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct Unsafe {
        pub unsafe_keyword: Keyword = expect::Keyword::Unsafe,
        pub arm: Arm = ast::<Arm>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct While {
        pub while_keyword: Keyword = expect::Keyword::While,
        pub condition: Expression = ast::<Expression>(),
        pub block: Block = ast::<Block>(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct Return {
        pub return_keyword: Keyword = expect::Keyword::Return,
        pub expression: Expression = ast::<Expression>().optional(),
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct Break {
        pub break_keyword: Keyword = expect::Keyword::Break,
    }
}

abstract_tree::abstract_tree! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
    pub struct Continue {
        pub continue_keyword: Keyword = expect::Keyword::Continue,
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    #{label = rayc_parser::expect::Label::Expression}
    pub enum Expression {
        RunWith(RunWith = ast::<RunWith>()),
        Handle(Handle = ast::<Handle>()),
        Closure(Closure = ast::<Closure>()),
        IfElse(IfElse = ast::<IfElse>()),
        Match(Match = ast::<Match>()),
        While(While = ast::<While>()),
        Unsafe(Unsafe = ast::<Unsafe>()),
        Return(Return = ast::<Return>()),
        Break(Break = ast::<Break>()),
        Continue(Continue = ast::<Continue>()),
        Binary(Binary = ast::<Binary>()),
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    #{fragment = Fragment::Delimited(DelimiterKind::Parenthesis)}
    pub struct Parenthesized {
        pub expressions: #[multi] Expression = ast::<Expression>()
            .repeat_all_with_separator(',')
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
pub struct Call {
        pub arguments: Parenthesized = ast::<Parenthesized>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct StructFieldInitialization {
        pub name: Identifier = expect::Identifier,
        pub equals: Punctuation = '=',
        pub expression: Expression = ast::<Expression>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    #{fragment = Fragment::Delimited(DelimiterKind::Brace)}
    pub struct StructFieldInitializations {
        pub fields: #[multi] StructFieldInitialization = ast::<StructFieldInitialization>()
            .repeat_all_with_separator(',')
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct StructInitialization {
        pub path: Path = ast::<Path>(),
        pub fields: StructFieldInitializations = ast::<StructFieldInitializations>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct DirectCall {
        pub path: Path = ast::<Path>(),
        pub call: Call = ast::<Call>()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct MatchArmClause {
        pub pattern: Pattern = ast::<Pattern>(),
        pub arm: Arm = ast::<Arm>(),
    }
}

abstract_tree::abstract_tree! {

    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    #{fragment = Fragment::Indentation}
    pub struct MatchBody {
        pub arms: #[multi] Passable<MatchArmClause> =
            ast::<Passable<MatchArmClause>>().line().repeat_all()
    }
}

abstract_tree::abstract_tree! {
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        StableHash,
        Encode,
        Decode
    )]
    pub struct Match {
        pub match_keyword: Keyword = expect::Keyword::Match,
        pub expression: Expression = ast::<Expression>(),
        pub body: MatchBody = ast::<MatchBody>()
    }
}
