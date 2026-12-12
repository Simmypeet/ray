use rayc_arena::{Arena, ID, state};
use rayc_source_file::ByteIndex;

use crate::{
    token::Token,
    tree::{Branch, FragmentKind, Node, OffsetMode, RelativeLocation},
};

#[derive(Debug, Clone, Copy)]
struct Anchor {
    branch: ID<Branch>,
    mode: OffsetMode,

    /// The absolute byte at the relative offset zero.
    origin: ByteIndex,
}

impl Anchor {
    const fn start_of(branch: ID<Branch>, start: ByteIndex) -> Self {
        Self { branch, mode: OffsetMode::Start, origin: start }
    }

    fn end_of(branch: ID<Branch>, arena: &Arena<Branch, state::Default>) -> Self {
        Self { branch, mode: OffsetMode::End, origin: arena[branch].absolute_end_byte_index }
    }

    const fn relativize(self, location: &mut RelativeLocation) {
        location.offset -= self.origin;
        location.mode = self.mode;
        location.relative_to = self.branch;
    }

    fn relativize_token<T>(self, token: &mut Token<T, RelativeLocation>) {
        for span in std::iter::once(&mut token.span).chain(&mut token.prior_insignificant) {
            self.relativize(&mut span.start);
            self.relativize(&mut span.end);
        }
    }
}

/// Makes the locations of the root's `nodes` relative.
pub(super) fn make_root_relative(
    arena: &mut Arena<Branch, state::Default>,
    root: ID<Branch>,
    nodes: &mut [Node],
) {
    make_children_relative(arena, root, Anchor::start_of(root, 0), nodes);
}

pub(super) fn make_fragment_relative(
    arena: &mut Arena<Branch, state::Default>,
    branch: ID<Branch>,
    start: ByteIndex,
    kind: &mut FragmentKind,
    nodes: &mut [Node],
) {
    let start = Anchor::start_of(branch, start);
    let after_nodes = make_children_relative(arena, branch, start, nodes);

    match kind {
        FragmentKind::Delimiter(delimiter) => {
            start.relativize_token(&mut delimiter.open);
            after_nodes.relativize_token(&mut delimiter.close);
        }

        FragmentKind::Indentation(indentation) => {
            start.relativize_token(&mut indentation.colon);
            start.relativize_token(&mut indentation.new_line);
        }
    }
}

fn make_children_relative(
    arena: &mut Arena<Branch, state::Default>,
    branch: ID<Branch>,
    start: Anchor,
    nodes: &mut [Node],
) -> Anchor {
    let mut anchor = start;

    for node in nodes {
        match node {
            Node::Leaf(token) => anchor.relativize_token(token),

            Node::Branch(child) => {
                let fragment = arena[*child].kind.as_fragment_mut().expect("a child is a fragment");
                fragment.parent = branch;
                anchor.relativize(&mut fragment.starting_location);

                // the node after a branch starts at its end
                anchor = Anchor::end_of(*child, arena);
            }
        }
    }

    anchor
}
