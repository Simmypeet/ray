//! The goals being proved, innermost last, with the answers of completed
//! ones.

use std::hash::Hash;

use rayc_hash::FxHashMap;

use crate::explain::Step;

/// The initial maximum nesting of goals in one root search.
pub const DEFAULT_MAX_DEPTH: usize = 64;

#[derive(Debug)]
struct Frame<G, P> {
    goal: G,
    introduced_by: Option<Step>,

    /// Cleared when the answer depends on the path to the goal.
    memo: bool,
    provisional: Option<P>,
}

/// The result of entering a goal.
#[derive(Debug)]
pub enum Entered<G, A> {
    Memoized(A),
    /// The goal is already being proved, from this frame on.
    Repeated(CycleStart),
    TooDeep,
    Active(ActiveGoal<G>),
}

/// The frame of the goal that a repeated goal repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CycleStart(usize);

/// A token proving that a goal was pushed onto the stack.
#[derive(Debug, PartialEq, Eq)]
pub struct ActiveGoal<G> {
    depth: usize,
    goal: G,
}

impl<G> ActiveGoal<G> {
    /// Returns whether the goal is the root of a search.
    pub const fn is_root(&self) -> bool { self.depth == 0 }
}

/// The stack of goals being proved and the memo of completed ones, with `P`
/// the provisional answer a repeated goal reads.
#[derive(Debug)]
pub struct GoalStack<G, A, P = ()> {
    frames: Vec<Frame<G, P>>,
    memo: FxHashMap<G, A>,
    max_depth: usize,
}

impl<G: Clone + Eq + Hash, A: Clone, P: Clone + PartialEq> GoalStack<G, A, P> {
    #[must_use]
    pub fn new(max_depth: usize) -> Self {
        Self { frames: Vec::new(), memo: FxHashMap::default(), max_depth }
    }

    pub const fn max_depth(&self) -> usize { self.max_depth }

    pub const fn is_empty(&self) -> bool { self.frames.is_empty() }

    /// Pushes `goal`, unless it's memoized, repeated or too deep.
    pub fn enter(&mut self, goal: G, introduced_by: Option<Step>) -> Entered<G, A> {
        if let Some(answer) = self.memo.get(&goal) {
            return Entered::Memoized(answer.clone());
        }

        // the goals above the repeated one depend on the path through it
        if let Some(start) = self.frames.iter().position(|frame| frame.goal == goal) {
            for frame in &mut self.frames[start + 1..] {
                frame.memo = false;
            }

            return Entered::Repeated(CycleStart(start));
        }

        if self.frames.len() >= self.max_depth {
            self.stop_memoizing();
            return Entered::TooDeep;
        }

        let active = ActiveGoal { depth: self.frames.len(), goal: goal.clone() };
        self.frames.push(Frame { goal, introduced_by, memo: true, provisional: None });

        Entered::Active(active)
    }

    /// Keeps every active goal from being memoized, as when a search limit
    /// that depends on the whole path is hit.
    pub fn stop_memoizing(&mut self) {
        for frame in &mut self.frames {
            frame.memo = false;
        }
    }

    /// Returns each active goal from `start` on, with the step into it.
    pub fn frames_from(&self, start: CycleStart) -> impl Iterator<Item = (&G, Option<Step>)> + '_ {
        self.frames[start.0..].iter().map(|frame| (&frame.goal, frame.introduced_by))
    }

    /// Returns each active goal, with the step into it.
    pub fn frames(&self) -> impl Iterator<Item = (&G, Option<Step>)> + '_ {
        self.frames_from(CycleStart(0))
    }

    /// Returns the provisional answer of the goal at `start`, assuming
    /// `initial` first.
    pub fn provisional(&mut self, start: CycleStart, initial: P) -> P {
        self.frames[start.0].provisional.get_or_insert(initial).clone()
    }

    /// Replaces a provisional answer that `revised` revises, returning whether
    /// it did and the goal must be proved again.
    pub fn revise(&mut self, active: &ActiveGoal<G>, revised: &P) -> bool {
        let frame = self.top(active);
        match &mut frame.provisional {
            Some(provisional) if provisional != revised => {
                *provisional = revised.clone();
                true
            }
            Some(_) | None => false,
        }
    }

    /// Pops the goal, memoizing `answer` unless it depends on the path.
    pub fn complete(&mut self, active: ActiveGoal<G>, answer: A) {
        self.top(&active);
        let frame = self.frames.pop().expect("an active goal must be present");
        if frame.memo {
            self.memo.insert(active.goal, answer);
        }
    }

    /// Forgets the memoized answers that `keep` rejects.
    pub fn forget(&mut self, mut keep: impl FnMut(&A) -> bool) {
        self.memo.retain(|_, answer| keep(answer));
    }

    fn top(&mut self, active: &ActiveGoal<G>) -> &mut Frame<G, P> {
        assert_eq!(active.depth + 1, self.frames.len(), "goals must leave in stack order");
        let frame = self.frames.last_mut().expect("an active goal must be present");
        assert!(frame.goal == active.goal, "the active goal token must match the stack");
        frame
    }
}
