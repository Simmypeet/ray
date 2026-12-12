//! Gives the branches of a [`Tree`](super::Tree) IDs that survive edits
//! elsewhere in the file.

use std::hash::{Hash, Hasher};

use fxhash::{FxHashMap, FxHashSet, FxHasher};
use rayc_arena::{Arena, ID, state};
use rayc_source_file::SourceFile;

use super::{
    Branch, BranchKind, DelimiterKind, FragmentKind, Node, ROOT_BRANCH_ID, RelativeLocation,
    absolute_location_in,
};
use crate::token::Token;

/// The kind of a fragment, without its tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum GeneralBranchKind {
    Delimited(DelimiterKind),
    Indented,
}

impl GeneralBranchKind {
    /// The kind of the fragment `branch`.
    fn of(branch: &Branch) -> Self {
        match &branch.kind {
            BranchKind::Fragment(fragment) => match &fragment.fragment_kind {
                FragmentKind::Delimiter(delimiter) => Self::Delimited(delimiter.delimiter),
                FragmentKind::Indentation(_) => Self::Indented,
            },
            BranchKind::Root => unreachable!("the root is not the child of a branch"),
        }
    }
}

/// Replaces the provisional IDs of the branches of `arena`, which number them
/// in the order they close, with IDs that depend only on where each branch
/// is: an edit elsewhere in the file keeps them, and with them the locations
/// of the tokens, which are relative to a branch.
///
/// The ID of a branch hashes:
///
/// - the ID of its parent, which tells it apart from the branches of other
///   parents, so that an edit to another function or item leaves it;
/// - its kind, and the text of the tokens of its parent before it on its line,
///   which tells apart most branches of a parent, such as the parameter lists
///   of `def a(...)` and `def b(...)`;
/// - how many branches of its parent with the same kind and text before them
///   precede it, which tells apart the rest, such as those of two lines
///   `print(a)` in a block.
///
/// It does not hash the text inside the branch: editing it keeps the IDs of
/// the branch and the branches inside it, and so the locations of the tokens
/// inside and after it.
pub(super) fn assign_branch_ids(
    mut arena: Arena<Branch, state::Default>,
    source: &SourceFile,
) -> Arena<Branch, state::Default> {
    let mut final_ids = FxHashMap::default();
    final_ids.insert(ROOT_BRANCH_ID, ROOT_BRANCH_ID);
    let mut used_ids = FxHashSet::default();
    used_ids.insert(ROOT_BRANCH_ID);

    // top-down, since the ID of a branch hashes the ID of its parent
    let mut stack = vec![ROOT_BRANCH_ID];
    while let Some(provisional_id) = stack.pop() {
        let parent_id = final_ids[&provisional_id];

        // the text of the tokens before the next branch on its line, with the
        // kinds of the branches among them
        let mut line = FxHasher::default();
        let mut occurrences = FxHashMap::<(GeneralBranchKind, u64), u64>::default();

        for node in &arena[provisional_id].nodes {
            match node {
                Node::Leaf(token) if token.kind.is_new_line() => line = FxHasher::default(),

                // the insignificant text before the token, such as a comment,
                // is left out
                Node::Leaf(token) => {
                    let start = absolute_location_in(&arena, &token.span.start);
                    let end = absolute_location_in(&arena, &token.span.end);
                    source.hashable_view(start..end).hash(&mut line);
                }

                Node::Branch(child) => {
                    let kind = GeneralBranchKind::of(&arena[*child]);
                    let context = (kind, line.finish());
                    let occurrence = occurrences.entry(context).or_default();

                    let mut hasher = FxHasher::default();
                    parent_id.hash(&mut hasher);
                    context.hash(&mut hasher);
                    occurrence.hash(&mut hasher);
                    *occurrence += 1;

                    // avoid hash collision
                    let mut attempt = 0u64;
                    let id = loop {
                        let mut final_hasher = hasher.clone();
                        attempt.hash(&mut final_hasher);

                        let candidate = ID::new(final_hasher.finish());
                        if used_ids.insert(candidate) {
                            break candidate;
                        }

                        attempt += 1;
                    };

                    final_ids.insert(*child, id);
                    stack.push(*child);
                    kind.hash(&mut line);
                }
            }
        }
    }

    for branch in arena.items_mut() {
        remap_branch(branch, &final_ids);
    }

    let mut remapped = Arena::new();
    for (provisional_id, branch) in arena {
        remapped
            .insert_with_id(final_ids[&provisional_id], branch)
            .expect("the final IDs are unique");
    }

    remapped
}

/// Replaces every branch ID in `branch` with its final ID in `final_ids`.
fn remap_branch(branch: &mut Branch, final_ids: &FxHashMap<ID<Branch>, ID<Branch>>) {
    match &mut branch.kind {
        BranchKind::Fragment(fragment) => {
            fragment.parent = final_ids[&fragment.parent];
            remap_location(&mut fragment.starting_location, final_ids);

            match &mut fragment.fragment_kind {
                FragmentKind::Delimiter(delimiter) => {
                    remap_token(&mut delimiter.open, final_ids);
                    remap_token(&mut delimiter.close, final_ids);
                }
                FragmentKind::Indentation(indentation) => {
                    remap_token(&mut indentation.colon, final_ids);
                    remap_token(&mut indentation.new_line, final_ids);
                }
            }
        }
        BranchKind::Root => {}
    }

    for node in &mut branch.nodes {
        match node {
            Node::Leaf(token) => remap_token(token, final_ids),
            Node::Branch(id) => *id = final_ids[id],
        }
    }
}

fn remap_token<T>(
    token: &mut Token<T, RelativeLocation>,
    final_ids: &FxHashMap<ID<Branch>, ID<Branch>>,
) {
    for span in std::iter::once(&mut token.span).chain(&mut token.prior_insignificant) {
        remap_location(&mut span.start, final_ids);
        remap_location(&mut span.end, final_ids);
    }
}

fn remap_location(location: &mut RelativeLocation, final_ids: &FxHashMap<ID<Branch>, ID<Branch>>) {
    location.relative_to = final_ids[&location.relative_to];
}
