//! Contains the definition of [`VecArena`].

use std::ops::{Index, IndexMut};

use qbice::{Decode, Encode, Identifiable, StableHash};

use crate::ID;

/// An append-only arena backed by a [`Vec`], whose [`ID`]s are the insertion
/// positions of their items.
#[derive(Debug, Clone, PartialEq, Eq, Hash, StableHash, Encode, Decode, Identifiable)]
pub struct VecArena<T> {
    items: Vec<T>,
}

impl<T> Default for VecArena<T> {
    fn default() -> Self { Self { items: Vec::new() } }
}

impl<T> VecArena<T> {
    /// Creates a new empty [`VecArena`].
    #[must_use]
    pub const fn new() -> Self { Self { items: Vec::new() } }

    /// Returns the number of items in the [`VecArena`].
    #[must_use]
    pub const fn len(&self) -> usize { self.items.len() }

    /// Returns `true` if the [`VecArena`] contains no items.
    #[must_use]
    pub const fn is_empty(&self) -> bool { self.items.is_empty() }

    /// Appends an item to the [`VecArena`] and returns its ID.
    pub fn insert(&mut self, item: T) -> ID<T> {
        let id = ID::new(self.items.len() as u64);
        self.items.push(item);

        id
    }

    /// Returns a reference to the item with the given ID.
    #[must_use]
    pub fn get(&self, id: ID<T>) -> Option<&T> { self.items.get(Self::position(id)?) }

    /// Returns a mutable reference to the item with the given ID.
    #[must_use]
    pub fn get_mut(&mut self, id: ID<T>) -> Option<&mut T> {
        self.items.get_mut(Self::position(id)?)
    }

    /// Checks if the [`VecArena`] contains an item with the given ID.
    #[must_use]
    pub fn contains_id(&self, id: ID<T>) -> bool { self.get(id).is_some() }

    /// Returns an iterator over the items in insertion order.
    pub fn items(&self) -> impl ExactSizeIterator<Item = &T> { self.items.iter() }

    pub fn items_mut(&mut self) -> impl ExactSizeIterator<Item = &mut T> { self.items.iter_mut() }

    /// Returns an iterator over the items with their IDs in insertion order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (ID<T>, &T)> + DoubleEndedIterator + Clone {
        self.items.iter().enumerate().map(|(index, item)| (ID::new(index as u64), item))
    }

    /// Returns a mutable iterator over the items with their IDs in insertion
    /// order.
    pub fn iter_mut(&mut self) -> impl ExactSizeIterator<Item = (ID<T>, &mut T)> {
        self.items.iter_mut().enumerate().map(|(index, item)| (ID::new(index as u64), item))
    }

    /// Returns an iterator over the IDs in insertion order.
    pub fn ids(&self) -> impl ExactSizeIterator<Item = ID<T>> + DoubleEndedIterator + Clone {
        (0..self.items.len()).map(|index| ID::new(index as u64))
    }

    fn position(id: ID<T>) -> Option<usize> { usize::try_from(id.index()).ok() }
}

impl<T> Index<ID<T>> for VecArena<T> {
    type Output = T;

    fn index(&self, id: ID<T>) -> &Self::Output {
        self.get(id).expect("ID should belong to this arena")
    }
}

impl<T> IndexMut<ID<T>> for VecArena<T> {
    fn index_mut(&mut self, id: ID<T>) -> &mut Self::Output {
        self.get_mut(id).expect("ID should belong to this arena")
    }
}
