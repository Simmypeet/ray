//! Contains the definition of the [`Diagnostic`] struct and related types.

use std::{fmt, future::Future};

use bon::{Builder, bon};
use qbice::{Decode, Encode, Identifiable, StableHash};
// re-export
pub use rayc_diagnostic_derive::{Codable, Report};
use rayc_qbice::TrackedEngine;
pub use rayc_source_file::ByteIndex;
use rayc_source_file::Span;

#[doc(hidden)]
pub mod __private {
    pub use linkme;
    use linkme::distributed_slice;
    pub use rayc_qbice::TrackedEngine;

    use crate::Registration;

    #[distributed_slice]
    pub static REGISTRATIONS: [Registration];
}

/// A diagnostic that can be rendered: a leaf that is both [`Codable`] and
/// [`Explain`], or an enum grouping diagnostics that derives it.
///
/// The reason for having an intermediate structs/enums instead of emitting
/// [`Rendered`] directly is to make the errors and warnings generation more
/// decoupled from the outside context. This will be seen greatly useful when
/// working with the incremental compilation, where the context outside may
/// change between compilation runs, but the structs/enums that implement this
/// trait will remain the same.
pub trait Report {
    /// Creates a diagnostic.
    fn report<'s, 'e>(
        &'s self,
        parameter: &'e TrackedEngine,
    ) -> impl Future<Output = Rendered<ByteIndex>> + Send + use<'s, 'e, Self>;
}

/// Gives a diagnostic its [`Code`]; derive it rather than implementing it.
pub trait Codable {
    /// Returns the code of the diagnostic.
    fn code(&self) -> Code;
}

/// Explains a diagnostic: everything [`Rendered`] shows except its code.
pub trait Explain {
    /// Creates the explanation.
    fn explain<'s, 'e>(
        &'s self,
        engine: &'e TrackedEngine,
    ) -> impl Future<Output = Explanation<ByteIndex>> + Send + use<'s, 'e, Self>;
}

impl<T: Codable + Explain + Sync> Report for T {
    async fn report(&self, engine: &TrackedEngine) -> Rendered<ByteIndex> {
        Rendered::new(self.code(), self.explain(engine).await)
    }
}

/// A stable name for a kind of diagnostic, shown as `owner::name`, where the
/// owner is the crate reporting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Code {
    package: &'static str,
    name: &'static str,
}

impl Code {
    /// Only `#[derive(Codable)]` creates codes, so that each is registered.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(package: &'static str, name: &'static str) -> Self { Self { package, name } }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let owner = self.package.strip_prefix("rayc_").unwrap_or(self.package);
        write!(f, "{owner}::{}", self.name)
    }
}

/// A code and the type reporting it, registered by `#[derive(Codable)]`.
#[derive(Debug, Clone, Copy)]
pub struct Registration {
    code: Code,
    type_name: &'static str,
}

impl Registration {
    #[doc(hidden)]
    #[must_use]
    pub const fn new(code: Code, type_name: &'static str) -> Self { Self { code, type_name } }

    /// Retrieves the registered code.
    #[must_use]
    pub const fn code(&self) -> Code { self.code }

    /// Retrieves the path of the type, or enum variant, reporting the code.
    #[must_use]
    pub const fn type_name(&self) -> &'static str { self.type_name }
}

/// Every code of the diagnostic types linked into the program.
pub fn registrations() -> impl Iterator<Item = &'static Registration> {
    __private::REGISTRATIONS.iter()
}

/// Enumeration of the severity levels of a diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub enum Severity {
    /// An informational message that does not prevent the program from
    /// compiling.
    Info,

    /// A warning that does not prevent the program from compiling.
    Warning,

    /// An error that prevents the program from compiling.
    Error,
}

/// Represents a region got displayed to the user with additional information
/// supplied.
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
    Decode,
    derive_new::new,
    Builder,
)]
pub struct Highlight<L> {
    /// Represents a region in the source code involved in the diagnostic
    /// displaying
    span: Span<L>,

    /// The additional message to display at the highlighted region.
    #[builder(into)]
    message: Option<String>,
}

impl<L> Highlight<L> {
    /// Retrieves the span of the highlight.
    #[must_use]
    pub const fn span(&self) -> &Span<L> { &self.span }

    /// Retrieves the message of the highlight, if any.
    #[must_use]
    pub fn message(&self) -> Option<&str> { self.message.as_deref() }
}

/// A strucut representing a diagnostic message ready to be displayed to the
/// user.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash, Identifiable,
)]
pub struct Rendered<L> {
    /// The severity of the diagnostic.
    severity: Severity,

    /// The primary highlight of the diagnostic, which is the most important
    /// region to be highlighted to the user.
    group: Group<L>,

    /// List of related notes to display to the user.
    ///
    /// Each of these notes will be rendered as a separate diagnostic, but
    /// they are still related to the main diagnostic.
    notes: Vec<Note<L>>,

    /// The rendered [`Code`]; owned, since a [`Rendered`] is decoded from the
    /// cache. Last, so it doesn't change the order diagnostics are sorted in.
    code: String,
}

/// What a diagnostic shows, without its [`Code`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explanation<L> {
    severity: Severity,
    group: Group<L>,
    notes: Vec<Note<L>>,
}

#[bon]
impl<L> Explanation<L> {
    /// Creates a builder for constructing an [`Explanation`].
    #[builder(finish_fn = build)]
    pub const fn builder(
        #[builder(default = Severity::Error)] severity: Severity,
        primary_highlight: Option<Highlight<L>>,
        #[builder(into)] message: String,
        #[builder(into)] help_message: Option<String>,
        #[builder(default = Vec::new())] related: Vec<Highlight<L>>,
        #[builder(default = Vec::new())] notes: Vec<Note<L>>,
    ) -> Self {
        Self { severity, group: Group { primary_highlight, message, help_message, related }, notes }
    }
}

impl<L> Rendered<L> {
    /// Private, so that every code comes from [`Codable`].
    fn new(code: Code, explanation: Explanation<L>) -> Self {
        let Explanation { severity, group, notes } = explanation;
        Self { severity, group, notes, code: code.to_string() }
    }

    /// Retrieves the code of the diagnostic, such as
    /// `borrowck::conflicting_borrow`.
    #[must_use]
    pub fn code(&self) -> &str { &self.code }

    /// Retrieves the severity of the diagnostic.
    #[must_use]
    pub const fn severity(&self) -> Severity { self.severity }

    /// Retrieves the primary highlight of the diagnostic, if any.
    #[must_use]
    pub const fn primary_highlight(&self) -> Option<&Highlight<L>> {
        self.group.primary_highlight.as_ref()
    }

    /// Retrieves the message of the diagnostic.
    #[must_use]
    pub fn message(&self) -> &str { &self.group.message }

    /// Retrieves the help message of the diagnostic, if any.
    #[must_use]
    pub fn help_message(&self) -> Option<&str> { self.group.help_message.as_deref() }

    /// Retrieves the related highlights of the diagnostic.
    #[must_use]
    pub fn related(&self) -> &[Highlight<L>] { &self.group.related }

    /// Retrieves the related notes of the diagnostic.
    #[must_use]
    pub fn notes(&self) -> &[Note<L>] { &self.notes }

    /// Retrieves the group of the diagnostic, which contains the primary
    /// highlight, the message, the help message, and the related
    /// highlights.
    #[must_use]
    pub const fn group(&self) -> &Group<L> { &self.group }
}

/// A struct used to attaching additional information to the main [`Rendered`]
/// diagnostic.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash, Identifiable,
)]
pub struct Note<L> {
    group: Group<L>,
}

#[bon]
impl<L> Note<L> {
    /// Creates a builder for constructing a [`Rendered`] diagnostic.
    #[builder(finish_fn = build)]
    pub const fn builder(
        primary_highlight: Option<Highlight<L>>,
        #[builder(into)] message: String,
        #[builder(into)] help_message: Option<String>,
        #[builder(default = Vec::new())] related: Vec<Highlight<L>>,
    ) -> Self {
        Self { group: Group { primary_highlight, message, help_message, related } }
    }
}

impl<L> Note<L> {
    /// Retrieves the primary highlight of the note, if any.
    #[must_use]
    pub const fn primary_highlight(&self) -> Option<&Highlight<L>> {
        self.group.primary_highlight.as_ref()
    }

    /// Retrieves the message of the note.
    #[must_use]
    pub fn message(&self) -> &str { &self.group.message }

    /// Retrieves the help message of the note, if any.
    #[must_use]
    pub fn help_message(&self) -> Option<&str> { self.group.help_message.as_deref() }

    /// Retrieves the related highlights of the note.
    #[must_use]
    pub fn related(&self) -> &[Highlight<L>] { &self.group.related }

    /// Retrieves the group of the note, which contains the primary highlight,
    /// the message, the help message, and the related highlights.
    #[must_use]
    pub const fn group(&self) -> &Group<L> { &self.group }
}

/// Represents a group of diagnostics that are related to each other and should
/// be displayed together.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash)]
pub struct Group<L> {
    /// The span location where the diagnostic occurred.
    primary_highlight: Option<Highlight<L>>,

    /// The message to display to the user.
    message: String,

    /// The optional help message to display to the user. This will be
    /// displayed alongside the main message.
    help_message: Option<String>,

    /// List of related useful information to display to the user.
    ///
    /// For example, for unimplemented methods, this could be a list of
    /// methods that need to be implemented.
    related: Vec<Highlight<L>>,
}

impl<L> Group<L> {
    /// Retrieves the primary highlight of the group, if any.
    #[must_use]
    pub const fn primary_highlight(&self) -> Option<&Highlight<L>> {
        self.primary_highlight.as_ref()
    }

    /// Retrieves the message of the group.
    #[must_use]
    pub fn message(&self) -> &str { &self.message }

    /// Retrieves the help message of the group, if any.
    #[must_use]
    pub fn help_message(&self) -> Option<&str> { self.help_message.as_deref() }

    /// Retrieves the related highlights of the group.
    #[must_use]
    pub fn related(&self) -> &[Highlight<L>] { &self.related }
}
