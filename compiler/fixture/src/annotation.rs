//! The comments a check fixture asserts its diagnostics with, written below
//! the lines they point at.

use std::ops::Range;

use rayc_diagnostic::Severity;

/// Where an annotation points, relative to where it's written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// `#   ^^^`: the character columns on the line above.
    Carets(Range<usize>),

    /// `#~^^`: the line that many lines above, skipping annotations.
    Up(usize),

    /// `#~?`: another file or nowhere.
    File,
}

/// The diagnostic an annotation expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    severity: Severity,

    /// A part of the primary message.
    message: String,
}

const SEVERITIES: [Severity; 3] = [Severity::Error, Severity::Warning, Severity::Info];

/// The name of `severity` in annotations.
const fn label(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "ERROR",
        Severity::Warning => "WARN",
        Severity::Info => "NOTE",
    }
}

impl Annotation {
    /// Expects a diagnostic with the first line of `message`.
    #[must_use]
    pub fn new(severity: Severity, message: &str) -> Self {
        Self { severity, message: message.lines().next().unwrap_or_default().to_owned() }
    }

    #[must_use]
    pub fn message(&self) -> &str { &self.message }

    /// Whether a diagnostic with these properties is the one expected.
    #[must_use]
    pub fn matches(&self, severity: Severity, message: &str) -> bool {
        self.severity == severity && message.contains(self.message.as_str())
    }

    /// Parses `line` as an annotation, or `None` for any other line.
    ///
    /// Carets not followed by a severity are an ordinary comment, so fixtures
    /// may still draw with them.
    #[must_use]
    pub fn parse(line: &str) -> Option<Result<(Placement, Self), String>> {
        let comment = line.trim_start().strip_prefix('#')?;
        if let Some(marker) = comment.strip_prefix('~') {
            return Some(Self::parse_marker(marker));
        }

        let carets = comment.trim_start();
        let count = carets.len() - carets.trim_start_matches('^').len();
        let body = carets[count..].strip_prefix(' ')?;
        let annotates = SEVERITIES.iter().any(|severity| {
            body.strip_prefix(label(*severity))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        });
        if count == 0 || !annotates {
            return None;
        }

        let start = line[..line.len() - carets.len()].chars().count();
        Some(
            Self::parse_body(body)
                .map(|annotation| (Placement::Carets(start..start + count), annotation)),
        )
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

        let body = body.strip_prefix(' ').ok_or("expected a space before the severity")?;
        Self::parse_body(body).map(|annotation| (placement, annotation))
    }

    /// Parses `<SEVERITY> <message part>`.
    fn parse_body(body: &str) -> Result<Self, String> {
        let (name, message) = body.split_once(' ').unwrap_or((body, ""));
        let severity = SEVERITIES
            .into_iter()
            .find(|severity| label(*severity) == name)
            .ok_or_else(|| format!("unknown severity `{name}`; expected ERROR, WARN or NOTE"))?;

        Ok(Self { severity, message: message.trim().to_owned() })
    }

    /// Writes the annotation at `placement`.
    ///
    /// Carets must start past the first column, which the `#` takes.
    #[must_use]
    pub fn format(&self, placement: &Placement) -> String {
        let marker = match placement {
            Placement::Carets(columns) => {
                assert!(columns.start > 0, "carets can't point at the first column");
                format!("#{}{}", " ".repeat(columns.start - 1), "^".repeat(columns.len()))
            }
            Placement::Up(count) => format!("#~{}", "^".repeat(*count)),
            Placement::File => "#~?".to_owned(),
        };

        format!("{marker} {} {}", label(self.severity), self.message).trim_end().to_owned()
    }
}
