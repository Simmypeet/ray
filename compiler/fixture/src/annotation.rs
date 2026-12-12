//! The comments a check fixture asserts its diagnostics with, written below
//! the lines they point at.

use std::ops::Range;

use rayc_diagnostic::Severity;

/// Where an annotation points, relative to where it's written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// `#   ^^^` or `#   ---`: the character columns on the line above.
    Carets(Range<usize>),

    /// `#~^^`: the line that many lines above, skipping annotations.
    Up(usize),

    /// `#~?`: another file or nowhere.
    File,
}

/// Which highlight of a diagnostic a label is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Highlight {
    Primary,
    Secondary,
}

/// What an annotation expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// `^^^ ERROR`: a diagnostic, at its primary highlight.
    Diagnostic(Severity),

    /// `^^^ [1]` or `--- [1]`: a highlight's label in the diagnostic of its
    /// group; `None` for `#~^` and `#~?`, which may be either.
    Label(Option<Highlight>),
}

/// The diagnostic or label an annotation expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    role: Role,

    /// The diagnostic whose labels must all be annotated; required for
    /// [`Role::Label`].
    group: Option<usize>,

    /// A part of the message, or of the label.
    message: String,
}

const SEVERITIES: [Severity; 3] = [Severity::Error, Severity::Warning, Severity::Info];

/// The name of `severity` in annotations.
const fn name(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "ERROR",
        Severity::Warning => "WARN",
        Severity::Info => "NOTE",
    }
}

impl Highlight {
    /// The character underlining this highlight.
    const fn mark(self) -> char {
        match self {
            Self::Primary => '^',
            Self::Secondary => '-',
        }
    }
}

impl Role {
    /// The character under the columns an annotation of this role points at.
    const fn mark(self) -> Option<char> {
        match self {
            Self::Diagnostic(_) => Some(Highlight::Primary.mark()),
            Self::Label(highlight) => match highlight {
                Some(highlight) => Some(highlight.mark()),
                None => None,
            },
        }
    }
}

impl Annotation {
    /// Expects a diagnostic with the first line of `message`.
    #[must_use]
    pub fn diagnostic(severity: Severity, group: Option<usize>, message: &str) -> Self {
        Self { role: Role::Diagnostic(severity), group, message: first_line(message) }
    }

    /// Expects `highlight` of the diagnostic of `group` to have `label`.
    #[must_use]
    pub fn label(highlight: Highlight, group: usize, label: Option<&str>) -> Self {
        Self {
            role: Role::Label(Some(highlight)),
            group: Some(group),
            message: label.map(first_line).unwrap_or_default(),
        }
    }

    #[must_use]
    pub const fn role(&self) -> Role { self.role }

    #[must_use]
    pub const fn group(&self) -> Option<usize> { self.group }

    #[must_use]
    pub fn message(&self) -> &str { &self.message }

    /// Whether a diagnostic of `severity` with `message` is the one expected.
    #[must_use]
    pub fn matches_diagnostic(&self, severity: Severity, message: &str) -> bool {
        self.role == Role::Diagnostic(severity) && message.contains(self.message.as_str())
    }

    /// Whether `highlight` with `label` is the one expected.
    #[must_use]
    pub fn matches_label(&self, highlight: Highlight, label: Option<&str>) -> bool {
        let Role::Label(expected) = self.role else { return false };

        expected.is_none_or(|expected| expected == highlight)
            && label.unwrap_or_default().contains(self.message.as_str())
    }

    /// Parses `line` as an annotation, or `None` for any other line.
    ///
    /// Marks not followed by a severity or a group are an ordinary comment,
    /// so fixtures may still draw with them.
    #[must_use]
    pub fn parse(line: &str) -> Option<Result<(Placement, Self), String>> {
        let comment = line.trim_start().strip_prefix('#')?;
        if let Some(marker) = comment.strip_prefix('~') {
            return Some(Self::parse_marker(marker));
        }

        let marks = comment.trim_start();
        let mark = marks.chars().next().filter(|mark| matches!(mark, '^' | '-'))?;
        let count = marks.len() - marks.trim_start_matches(mark).len();
        let body = marks[count..].strip_prefix(' ')?;
        if !Self::annotates(body) {
            return None;
        }

        let start = line[..line.len() - marks.len()].chars().count();
        let highlight = if mark == Highlight::Primary.mark() {
            Highlight::Primary
        } else {
            Highlight::Secondary
        };
        let parsed = Self::parse_body(body, Some(highlight)).and_then(|annotation| {
            if annotation.role.mark() == Some(mark) {
                Ok((Placement::Carets(start..start + count), annotation))
            } else {
                Err("expected `^` under a diagnostic".to_owned())
            }
        });

        Some(parsed)
    }

    /// Whether `body` reads as an annotation rather than a drawing.
    fn annotates(body: &str) -> bool {
        let starts_word = |rest: &str| rest.is_empty() || rest.starts_with([' ', '[']);
        body.starts_with('[')
            || SEVERITIES
                .iter()
                .any(|severity| body.strip_prefix(name(*severity)).is_some_and(starts_word))
    }

    fn parse_marker(marker: &str) -> Result<(Placement, Self), String> {
        let (placement, body) = if let Some(body) = marker.strip_prefix('?') {
            (Placement::File, body)
        } else {
            let count = marker.len() - marker.trim_start_matches('^').len();
            if count == 0 {
                return Err("expected `#~^` or `#~?`".to_owned());
            }
            (Placement::Up(count), &marker[count..])
        };

        let body = body.strip_prefix(' ').ok_or("expected a space after the marker")?;
        Self::parse_body(body, None).map(|annotation| (placement, annotation))
    }

    /// Parses `<SEVERITY>[<group>] <message part>` or `[<group>] <label part>`,
    /// the latter a label on `highlight`.
    fn parse_body(body: &str, highlight: Option<Highlight>) -> Result<Self, String> {
        let (head, message) = body.split_once(' ').unwrap_or((body, ""));
        let (severity, group) = match head.split_once('[') {
            Some((severity, group)) => {
                let group = group
                    .strip_suffix(']')
                    .and_then(|group| group.parse().ok())
                    .ok_or_else(|| format!("expected `[<number>]`, found `[{group}`"))?;
                (severity, Some(group))
            }
            None => (head, None),
        };

        let role = if severity.is_empty() {
            Role::Label(highlight)
        } else {
            let severity =
                SEVERITIES.into_iter().find(|known| name(*known) == severity).ok_or_else(|| {
                    format!("unknown severity `{severity}`; expected ERROR, WARN or NOTE")
                })?;
            Role::Diagnostic(severity)
        };
        if matches!(role, Role::Label(_)) && group.is_none() {
            return Err("expected a severity or a group".to_owned());
        }

        Ok(Self { role, group, message: message.trim().to_owned() })
    }

    /// Writes the annotation at `placement`.
    ///
    /// Carets must start past the first column, which the `#` takes.
    #[must_use]
    pub fn format(&self, placement: &Placement) -> String {
        let marker = match placement {
            Placement::Carets(columns) => {
                assert!(columns.start > 0, "carets can't point at the first column");
                let mark = self.role.mark().expect("carets know their highlight");
                format!(
                    "#{}{}",
                    " ".repeat(columns.start - 1),
                    mark.to_string().repeat(columns.len())
                )
            }
            Placement::Up(count) => format!("#~{}", "^".repeat(*count)),
            Placement::File => "#~?".to_owned(),
        };
        let severity = match self.role {
            Role::Diagnostic(severity) => name(severity),
            Role::Label(_) => "",
        };
        let group = self.group.map(|group| format!("[{group}]")).unwrap_or_default();

        format!("{marker} {severity}{group} {}", self.message).trim_end().to_owned()
    }
}

fn first_line(message: &str) -> String { message.lines().next().unwrap_or_default().to_owned() }
