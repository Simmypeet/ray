use rayc_handler::Handler2;
use rayc_semantic_element::coroutine_marker::CoroutineMarker;

use crate::Diagnostic;

/// Result of analyzing a function for memory safety, including the diagnostics
/// found and marker predicates that depend on hidden coroutines.
#[derive(Debug, Default)]
pub struct AnalyzeResult {
    diagnostics: Vec<Diagnostic>,
    coroutine_markers: Vec<CoroutineMarker>,
}

impl AnalyzeResult {
    #[must_use]
    pub fn new() -> Self { Self::default() }

    pub fn extend_coroutine_markers(&mut self, markers: impl IntoIterator<Item = CoroutineMarker>) {
        self.coroutine_markers.extend(markers);
    }

    pub fn extend_diagnostics(&mut self, diagnostics: impl IntoIterator<Item = Diagnostic>) {
        self.diagnostics.extend(diagnostics);
    }

    #[must_use]
    pub fn into_parts(self) -> (Vec<Diagnostic>, Vec<CoroutineMarker>) {
        (self.diagnostics, self.coroutine_markers)
    }
}

impl Handler2<Diagnostic> for AnalyzeResult {
    fn receive(&mut self, error: Diagnostic) { self.diagnostics.push(error); }
}
