//! Streaming iterators: items borrow from the iterator, so each one is only
//! reachable by reference until the next advance.
//!
//! [`StreamingIterator`] and [`StreamingIteratorMut`] carry the methods and
//! adapters of the `streaming-iterator` 0.1.9 traits that `tree-sitter`
//! re-exports (default features, so no `owned`, and no `rev` because no
//! double-ended streaming trait exists here). Both traits are re-exported at
//! the crate root. The code is adapted from `streaming-iterator` 0.1.9,
//! Copyright (c) 2016 Steven Fackler, used under its MIT license, whose notice
//! is in `streaming_iterator.LICENSE` next to this file.
//!
//! Loop with `while let Some(item) = iter.next()` over an existing iterator,
//! or consume it with an adapter:
//!
//! ```
//! use tensor_syntax::StreamingIterator;
//!
//! struct Countdown(u32, Option<u32>);
//!
//! impl StreamingIterator for Countdown {
//!     type Item = u32;
//!     fn advance(&mut self) {
//!         self.1 = self.0.checked_sub(1);
//!         self.0 = self.1.unwrap_or(0);
//!     }
//!     fn get(&self) -> Option<&u32> {
//!         self.1.as_ref()
//!     }
//! }
//!
//! let mut countdown = Countdown(3, None);
//! let mut seen = Vec::new();
//! while let Some(&left) = countdown.next() {
//!     seen.push(left);
//! }
//! assert_eq!(seen, [2, 1, 0]);
//! assert_eq!(Countdown(5, None).filter(|left| *left % 2 == 0).count(), 3);
//! let doubled: Vec<u32> = Countdown(3, None).map_deref(|left| left * 2).collect();
//! assert_eq!(doubled, [4, 2, 0]);
//! ```

/// An iterator whose items borrow from the iterator itself.
pub trait StreamingIterator {
    /// The type of the elements being iterated over.
    type Item: ?Sized;

    /// Advances to the next element. Iterators start before the first
    /// element, so call this before [`get`](Self::get). Advancing after the
    /// end is unspecified.
    fn advance(&mut self);

    /// The current element. Calling this before the first
    /// [`advance`](Self::advance) is unspecified.
    fn get(&self) -> Option<&Self::Item>;

    /// Advances and returns the next element: `advance` followed by `get`.
    #[inline]
    fn next(&mut self) -> Option<&Self::Item> {
        self.advance();
        Self::get(self)
    }

    /// Bounds on the remaining length.
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, None)
    }

    /// Whether [`get`](Self::get) returns `None`.
    #[inline]
    fn is_done(&self) -> bool {
        self.get().is_none()
    }

    /// Whether every remaining element satisfies `f`.
    #[inline]
    fn all<F>(&mut self, mut f: F) -> bool
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        while let Some(item) = self.next() {
            if !f(item) {
                return false;
            }
        }
        true
    }

    /// Whether any remaining element satisfies `f`.
    #[inline]
    fn any<F>(&mut self, mut f: F) -> bool
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        !self.all(|item| !f(item))
    }

    /// Borrows the iterator, so adapters can run without consuming it.
    #[inline]
    fn by_ref(&mut self) -> &mut Self
    where
        Self: Sized,
    {
        self
    }

    /// Iterates over `self`, then over `other`.
    #[inline]
    fn chain<I>(self, other: I) -> Chain<Self, I>
    where
        Self: Sized,
        I: StreamingIterator<Item = Self::Item> + Sized,
    {
        Chain {
            a: self,
            b: other,
            on_b: false,
        }
    }

    /// A regular iterator over clones of the elements.
    #[inline]
    fn cloned(self) -> Cloned<Self>
    where
        Self: Sized,
        Self::Item: Clone,
    {
        Cloned(self)
    }

    /// A regular iterator over copies of the elements.
    #[inline]
    fn copied(self) -> Copied<Self>
    where
        Self: Sized,
        Self::Item: Copy,
    {
        Copied(self)
    }

    /// Consumes the iterator and counts the remaining elements.
    #[inline]
    fn count(self) -> usize
    where
        Self: Sized,
    {
        self.fold(0, |count, _| count + 1)
    }

    /// Yields only the elements that satisfy `f`.
    #[inline]
    fn filter<F>(self, f: F) -> Filter<Self, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        Filter { it: self, f }
    }

    /// Filters and maps elements with `f`.
    #[inline]
    fn filter_map<B, F>(self, f: F) -> FilterMap<Self, B, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> Option<B>,
    {
        FilterMap {
            it: self,
            f,
            item: None,
        }
    }

    /// Flattens the streaming iterators that `f` returns for each element.
    #[inline]
    fn flat_map<J, F>(self, f: F) -> FlatMap<Self, J, F>
    where
        Self: Sized,
        J: StreamingIterator,
        F: FnMut(&Self::Item) -> J,
    {
        FlatMap {
            it: self,
            f,
            sub_iter: None,
        }
    }

    /// A regular iterator that filters and maps elements with `f`.
    #[inline]
    fn filter_map_deref<B, F>(self, f: F) -> FilterMapDeref<Self, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> Option<B>,
    {
        FilterMapDeref { it: self, f }
    }

    /// Advances to the first element that satisfies `f` and returns it.
    #[inline]
    fn find<F>(&mut self, mut f: F) -> Option<&Self::Item>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        loop {
            self.advance();
            match Self::get(self) {
                Some(item) if !f(item) => {}
                _ => break,
            }
        }
        Self::get(self)
    }

    /// An iterator whose `get` returns `None` before the first advance.
    /// After exhaustion, it stays empty and reports an exact zero size hint.
    #[inline]
    fn fuse(self) -> Fuse<Self>
    where
        Self: Sized,
    {
        Fuse {
            it: self,
            state: FuseState::Start,
        }
    }

    /// Calls `f` once on each element as the iterator advances to it.
    #[inline]
    fn inspect<F>(self, f: F) -> Inspect<Self, F>
    where
        F: FnMut(&Self::Item),
        Self: Sized,
    {
        Inspect { it: self, f }
    }

    /// Transforms each element with `f`.
    #[inline]
    fn map<B, F>(self, f: F) -> Map<Self, B, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> B,
    {
        Map {
            it: self,
            f,
            item: None,
        }
    }

    /// A regular iterator over `f` applied to each element.
    #[inline]
    fn map_deref<B, F>(self, f: F) -> MapDeref<Self, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> B,
    {
        MapDeref { it: self, f }
    }

    /// Transforms each element into a reference into it. `f` runs only when
    /// an element is read, so skipping (for example with `nth`) avoids it.
    #[inline]
    fn map_ref<B: ?Sized, F>(self, f: F) -> MapRef<Self, F>
    where
        Self: Sized,
        F: Fn(&Self::Item) -> &B,
    {
        MapRef { it: self, f }
    }

    /// Skips `n` elements and returns the next one.
    #[inline]
    fn nth(&mut self, n: usize) -> Option<&Self::Item> {
        for _ in 0..n {
            self.advance();
            if self.is_done() {
                return None;
            }
        }
        self.next()
    }

    /// Index of the first remaining element that satisfies `f`.
    #[inline]
    fn position<F>(&mut self, mut f: F) -> Option<usize>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        let mut n = 0;
        while let Some(item) = self.next() {
            if f(item) {
                return Some(n);
            }
            n += 1;
        }
        None
    }

    /// Skips the first `n` elements.
    #[inline]
    fn skip(self, n: usize) -> Skip<Self>
    where
        Self: Sized,
    {
        Skip { it: self, n }
    }

    /// Skips leading elements that satisfy `f`.
    #[inline]
    fn skip_while<F>(self, f: F) -> SkipWhile<Self, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        SkipWhile {
            it: self,
            f,
            done: false,
        }
    }

    /// Yields at most `n` elements.
    #[inline]
    fn take(self, n: usize) -> Take<Self>
    where
        Self: Sized,
    {
        Take {
            it: self,
            n,
            done: false,
        }
    }

    /// Yields leading elements while they satisfy `f`.
    #[inline]
    fn take_while<F>(self, f: F) -> TakeWhile<Self, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        TakeWhile {
            it: self,
            f,
            done: false,
        }
    }

    /// Folds every remaining element into an accumulator.
    #[inline]
    fn fold<B, F>(mut self, init: B, mut f: F) -> B
    where
        Self: Sized,
        F: FnMut(B, &Self::Item) -> B,
    {
        let mut acc = init;
        while let Some(item) = self.next() {
            acc = f(acc, item);
        }
        acc
    }

    /// Calls `f` on every remaining element.
    #[inline]
    fn for_each<F>(self, mut f: F)
    where
        Self: Sized,
        F: FnMut(&Self::Item),
    {
        self.fold((), move |(), item| f(item));
    }
}

impl<I: StreamingIterator + ?Sized> StreamingIterator for &mut I {
    type Item = I::Item;

    #[inline]
    fn advance(&mut self) {
        (**self).advance();
    }

    #[inline]
    fn get(&self) -> Option<&Self::Item> {
        (**self).get()
    }

    #[inline]
    fn next(&mut self) -> Option<&Self::Item> {
        (**self).next()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (**self).size_hint()
    }

    #[inline]
    fn is_done(&self) -> bool {
        (**self).is_done()
    }
}

/// A streaming iterator whose elements can also be borrowed mutably.
pub trait StreamingIteratorMut: StreamingIterator {
    /// The current element, mutably. Calling this before the first
    /// [`advance`](StreamingIterator::advance) is unspecified.
    fn get_mut(&mut self) -> Option<&mut Self::Item>;

    /// Advances and returns the next element mutably: `advance` followed by
    /// `get_mut`.
    #[inline]
    fn next_mut(&mut self) -> Option<&mut Self::Item> {
        self.advance();
        self.get_mut()
    }

    /// Folds every remaining element, borrowed mutably, into an accumulator.
    #[inline]
    fn fold_mut<B, F>(mut self, init: B, mut f: F) -> B
    where
        Self: Sized,
        F: FnMut(B, &mut Self::Item) -> B,
    {
        let mut acc = init;
        while let Some(item) = self.next_mut() {
            acc = f(acc, item);
        }
        acc
    }

    /// Calls `f` on every remaining element, borrowed mutably.
    #[inline]
    fn for_each_mut<F>(self, mut f: F)
    where
        Self: Sized,
        F: FnMut(&mut Self::Item),
    {
        self.fold_mut((), move |(), item| f(item));
    }

    /// A regular iterator over `f` applied to each element, borrowed mutably.
    #[inline]
    fn map_deref_mut<B, F>(self, f: F) -> MapDerefMut<Self, F>
    where
        Self: Sized,
        F: FnMut(&mut Self::Item) -> B,
    {
        MapDerefMut { it: self, f }
    }

    /// Flattens elements that are themselves streaming iterators.
    #[inline]
    fn flatten(self) -> Flatten<Self>
    where
        Self: Sized,
        Self::Item: StreamingIterator,
    {
        Flatten {
            iter: self,
            first: true,
        }
    }
}

impl<I: StreamingIteratorMut + ?Sized> StreamingIteratorMut for &mut I {
    #[inline]
    fn get_mut(&mut self) -> Option<&mut Self::Item> {
        (**self).get_mut()
    }

    #[inline]
    fn next_mut(&mut self) -> Option<&mut Self::Item> {
        (**self).next_mut()
    }
}

/// Elements of one iterator, then of another. See [`StreamingIterator::chain`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct Chain<A, B> {
    a: A,
    b: B,
    on_b: bool,
}

impl<A, B> StreamingIterator for Chain<A, B>
where
    A: StreamingIterator,
    B: StreamingIterator<Item = A::Item>,
{
    type Item = A::Item;

    #[inline]
    fn advance(&mut self) {
        if self.on_b {
            self.b.advance();
        } else {
            self.a.advance();
            if self.a.is_done() {
                self.on_b = true;
                self.b.advance();
            }
        }
    }

    #[inline]
    fn get(&self) -> Option<&Self::Item> {
        if self.on_b {
            self.b.get()
        } else {
            self.a.get()
        }
    }

    #[inline]
    fn is_done(&self) -> bool {
        if self.on_b {
            self.b.is_done()
        } else {
            self.a.is_done()
        }
    }
}

impl<A, B> StreamingIteratorMut for Chain<A, B>
where
    A: StreamingIteratorMut,
    B: StreamingIteratorMut<Item = A::Item>,
{
    #[inline]
    fn get_mut(&mut self) -> Option<&mut Self::Item> {
        if self.on_b {
            self.b.get_mut()
        } else {
            self.a.get_mut()
        }
    }
}

/// A regular iterator over clones of the elements. See
/// [`StreamingIterator::cloned`].
#[derive(Clone, Debug)]
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct Cloned<I>(I);

impl<I> Iterator for Cloned<I>
where
    I: StreamingIterator,
    I::Item: Clone,
{
    type Item = I::Item;

    #[inline]
    fn next(&mut self) -> Option<I::Item> {
        self.0.next().cloned()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

/// A regular iterator over copies of the elements. See
/// [`StreamingIterator::copied`].
#[derive(Clone, Debug)]
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct Copied<I>(I);

impl<I> Iterator for Copied<I>
where
    I: StreamingIterator,
    I::Item: Copy,
{
    type Item = I::Item;

    #[inline]
    fn next(&mut self) -> Option<I::Item> {
        self.0.next().copied()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

/// Elements that satisfy a predicate. See [`StreamingIterator::filter`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct Filter<I, F> {
    it: I,
    f: F,
}

impl<I, F> StreamingIterator for Filter<I, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> bool,
{
    type Item = I::Item;

    #[inline]
    fn advance(&mut self) {
        while let Some(item) = self.it.next() {
            if (self.f)(item) {
                break;
            }
        }
    }

    #[inline]
    fn get(&self) -> Option<&I::Item> {
        self.it.get()
    }

    #[inline]
    fn is_done(&self) -> bool {
        self.it.is_done()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.it.size_hint().1)
    }
}

impl<I, F> StreamingIteratorMut for Filter<I, F>
where
    I: StreamingIteratorMut,
    F: FnMut(&I::Item) -> bool,
{
    #[inline]
    fn get_mut(&mut self) -> Option<&mut I::Item> {
        self.it.get_mut()
    }
}

/// Elements filtered and mapped by a closure. See
/// [`StreamingIterator::filter_map`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct FilterMap<I, B, F> {
    it: I,
    f: F,
    item: Option<B>,
}

impl<I, B, F> StreamingIterator for FilterMap<I, B, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> Option<B>,
{
    type Item = B;

    #[inline]
    fn advance(&mut self) {
        while let Some(item) = self.it.next() {
            if let Some(mapped) = (self.f)(item) {
                self.item = Some(mapped);
                return;
            }
        }
        self.item = None;
    }

    #[inline]
    fn get(&self) -> Option<&B> {
        self.item.as_ref()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.it.size_hint().1)
    }
}

impl<I, B, F> StreamingIteratorMut for FilterMap<I, B, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> Option<B>,
{
    #[inline]
    fn get_mut(&mut self) -> Option<&mut B> {
        self.item.as_mut()
    }
}

/// Elements of the streaming iterators a closure returns. See
/// [`StreamingIterator::flat_map`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct FlatMap<I, J, F> {
    it: I,
    f: F,
    sub_iter: Option<J>,
}

impl<I, J, F> StreamingIterator for FlatMap<I, J, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> J,
    J: StreamingIterator,
{
    type Item = J::Item;

    #[inline]
    fn advance(&mut self) {
        loop {
            if let Some(sub) = &mut self.sub_iter {
                sub.advance();
                if !sub.is_done() {
                    return;
                }
            }
            match self.it.next() {
                Some(item) => self.sub_iter = Some((self.f)(item)),
                None => return,
            }
        }
    }

    #[inline]
    fn get(&self) -> Option<&Self::Item> {
        self.sub_iter.as_ref().and_then(J::get)
    }

    #[inline]
    fn is_done(&self) -> bool {
        self.sub_iter.as_ref().is_none_or(J::is_done)
    }
}

impl<I, J, F> StreamingIteratorMut for FlatMap<I, J, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> J,
    J: StreamingIteratorMut,
{
    #[inline]
    fn get_mut(&mut self) -> Option<&mut Self::Item> {
        self.sub_iter.as_mut().and_then(J::get_mut)
    }
}

/// Elements of nested streaming iterators. See
/// [`StreamingIteratorMut::flatten`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct Flatten<I> {
    iter: I,
    first: bool,
}

impl<I> StreamingIterator for Flatten<I>
where
    I: StreamingIteratorMut,
    I::Item: StreamingIterator,
{
    type Item = <I::Item as StreamingIterator>::Item;

    #[inline]
    fn advance(&mut self) {
        if self.first {
            self.first = false;
            self.iter.advance();
        }
        while let Some(inner) = self.iter.get_mut() {
            inner.advance();
            if !inner.is_done() {
                break;
            }
            self.iter.advance();
        }
    }

    #[inline]
    fn get(&self) -> Option<&Self::Item> {
        self.iter.get().and_then(I::Item::get)
    }

    #[inline]
    fn is_done(&self) -> bool {
        self.iter.get().is_none_or(I::Item::is_done)
    }
}

impl<I> StreamingIteratorMut for Flatten<I>
where
    I: StreamingIteratorMut,
    I::Item: StreamingIteratorMut,
{
    #[inline]
    fn get_mut(&mut self) -> Option<&mut Self::Item> {
        self.iter.get_mut().and_then(I::Item::get_mut)
    }
}

/// A regular iterator that filters and maps elements. See
/// [`StreamingIterator::filter_map_deref`].
#[derive(Clone, Debug)]
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct FilterMapDeref<I, F> {
    it: I,
    f: F,
}

impl<I, B, F> Iterator for FilterMapDeref<I, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> Option<B>,
{
    type Item = B;

    #[inline]
    fn next(&mut self) -> Option<B> {
        while let Some(item) = self.it.next() {
            if let Some(mapped) = (self.f)(item) {
                return Some(mapped);
            }
        }
        None
    }
}

#[derive(Clone, Copy, Debug)]
enum FuseState {
    Start,
    Middle,
    End,
}

/// An iterator that is well defined before and after iteration. See
/// [`StreamingIterator::fuse`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct Fuse<I> {
    it: I,
    state: FuseState,
}

impl<I: StreamingIterator> StreamingIterator for Fuse<I> {
    type Item = I::Item;

    #[inline]
    fn advance(&mut self) {
        if matches!(self.state, FuseState::End) {
            return;
        }
        self.it.advance();
        self.state = if self.it.is_done() {
            FuseState::End
        } else {
            FuseState::Middle
        };
    }

    #[inline]
    fn get(&self) -> Option<&I::Item> {
        match self.state {
            FuseState::Middle => self.it.get(),
            FuseState::Start | FuseState::End => None,
        }
    }

    #[inline]
    fn is_done(&self) -> bool {
        !matches!(self.state, FuseState::Middle)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        if matches!(self.state, FuseState::End) {
            // A non-fused source may advertise additional items after None.
            (0, Some(0))
        } else {
            self.it.size_hint()
        }
    }

    #[inline]
    fn next(&mut self) -> Option<&I::Item> {
        if matches!(self.state, FuseState::End) {
            return None;
        }
        let item = self.it.next();
        self.state = if item.is_some() {
            FuseState::Middle
        } else {
            FuseState::End
        };
        item
    }
}

impl<I: StreamingIteratorMut> StreamingIteratorMut for Fuse<I> {
    #[inline]
    fn get_mut(&mut self) -> Option<&mut I::Item> {
        match self.state {
            FuseState::Middle => self.it.get_mut(),
            FuseState::Start | FuseState::End => None,
        }
    }
}

/// Calls a closure on each element as it is reached. See
/// [`StreamingIterator::inspect`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct Inspect<I, F> {
    it: I,
    f: F,
}

impl<I, F> StreamingIterator for Inspect<I, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item),
{
    type Item = I::Item;

    #[inline]
    fn advance(&mut self) {
        if let Some(item) = self.it.next() {
            (self.f)(item);
        }
    }

    #[inline]
    fn get(&self) -> Option<&Self::Item> {
        self.it.get()
    }

    #[inline]
    fn is_done(&self) -> bool {
        self.it.is_done()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.it.size_hint()
    }
}

impl<I, F> StreamingIteratorMut for Inspect<I, F>
where
    I: StreamingIteratorMut,
    F: FnMut(&I::Item),
{
    #[inline]
    fn get_mut(&mut self) -> Option<&mut Self::Item> {
        self.it.get_mut()
    }
}

/// Elements transformed by a closure. See [`StreamingIterator::map`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct Map<I, B, F> {
    it: I,
    f: F,
    item: Option<B>,
}

impl<I, B, F> StreamingIterator for Map<I, B, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> B,
{
    type Item = B;

    #[inline]
    fn advance(&mut self) {
        self.item = self.it.next().map(&mut self.f);
    }

    #[inline]
    fn get(&self) -> Option<&B> {
        self.item.as_ref()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.it.size_hint()
    }
}

impl<I, B, F> StreamingIteratorMut for Map<I, B, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> B,
{
    #[inline]
    fn get_mut(&mut self) -> Option<&mut B> {
        self.item.as_mut()
    }
}

/// A regular iterator over a closure applied to each element. See
/// [`StreamingIterator::map_deref`].
#[derive(Clone, Debug)]
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct MapDeref<I, F> {
    it: I,
    f: F,
}

impl<I, B, F> Iterator for MapDeref<I, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> B,
{
    type Item = B;

    #[inline]
    fn next(&mut self) -> Option<B> {
        self.it.next().map(&mut self.f)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.it.size_hint()
    }
}

/// A regular iterator over a closure applied to each element, borrowed
/// mutably. See [`StreamingIteratorMut::map_deref_mut`].
#[derive(Clone, Debug)]
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct MapDerefMut<I, F> {
    it: I,
    f: F,
}

impl<I, B, F> Iterator for MapDerefMut<I, F>
where
    I: StreamingIteratorMut,
    F: FnMut(&mut I::Item) -> B,
{
    type Item = B;

    #[inline]
    fn next(&mut self) -> Option<B> {
        self.it.next_mut().map(&mut self.f)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.it.size_hint()
    }
}

/// References into each element, chosen by a closure. See
/// [`StreamingIterator::map_ref`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct MapRef<I, F> {
    it: I,
    f: F,
}

impl<I, B: ?Sized, F> StreamingIterator for MapRef<I, F>
where
    I: StreamingIterator,
    F: Fn(&I::Item) -> &B,
{
    type Item = B;

    #[inline]
    fn advance(&mut self) {
        self.it.advance();
    }

    #[inline]
    fn get(&self) -> Option<&B> {
        self.it.get().map(&self.f)
    }

    #[inline]
    fn is_done(&self) -> bool {
        self.it.is_done()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.it.size_hint()
    }

    #[inline]
    fn next(&mut self) -> Option<&B> {
        self.it.next().map(&self.f)
    }
}

/// Elements after the first `n`. See [`StreamingIterator::skip`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct Skip<I> {
    it: I,
    n: usize,
}

impl<I: StreamingIterator> StreamingIterator for Skip<I> {
    type Item = I::Item;

    #[inline]
    fn advance(&mut self) {
        self.it.nth(self.n);
        self.n = 0;
    }

    #[inline]
    fn get(&self) -> Option<&I::Item> {
        self.it.get()
    }

    #[inline]
    fn is_done(&self) -> bool {
        self.it.is_done()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let (low, high) = self.it.size_hint();
        (
            low.saturating_sub(self.n),
            high.map(|high| high.saturating_sub(self.n)),
        )
    }
}

impl<I: StreamingIteratorMut> StreamingIteratorMut for Skip<I> {
    #[inline]
    fn get_mut(&mut self) -> Option<&mut Self::Item> {
        self.it.get_mut()
    }
}

/// Elements after a leading run that satisfies a predicate. See
/// [`StreamingIterator::skip_while`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct SkipWhile<I, F> {
    it: I,
    f: F,
    done: bool,
}

impl<I, F> StreamingIterator for SkipWhile<I, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> bool,
{
    type Item = I::Item;

    #[inline]
    fn advance(&mut self) {
        if self.done {
            self.it.advance();
        } else {
            let f = &mut self.f;
            self.it.find(|item| !f(item));
            self.done = true;
        }
    }

    #[inline]
    fn get(&self) -> Option<&I::Item> {
        self.it.get()
    }

    #[inline]
    fn is_done(&self) -> bool {
        self.it.is_done()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.it.size_hint().1)
    }
}

impl<I, F> StreamingIteratorMut for SkipWhile<I, F>
where
    I: StreamingIteratorMut,
    F: FnMut(&I::Item) -> bool,
{
    #[inline]
    fn get_mut(&mut self) -> Option<&mut Self::Item> {
        self.it.get_mut()
    }
}

/// At most `n` elements. See [`StreamingIterator::take`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct Take<I> {
    it: I,
    n: usize,
    done: bool,
}

impl<I: StreamingIterator> StreamingIterator for Take<I> {
    type Item = I::Item;

    #[inline]
    fn advance(&mut self) {
        if self.n == 0 {
            self.done = true;
        } else {
            self.it.advance();
            self.n -= 1;
        }
    }

    #[inline]
    fn get(&self) -> Option<&I::Item> {
        if self.done {
            None
        } else {
            self.it.get()
        }
    }

    #[inline]
    fn is_done(&self) -> bool {
        self.done || self.it.is_done()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.it.size_hint().0.min(self.n), Some(self.n))
    }
}

impl<I: StreamingIteratorMut> StreamingIteratorMut for Take<I> {
    #[inline]
    fn get_mut(&mut self) -> Option<&mut I::Item> {
        if self.done {
            None
        } else {
            self.it.get_mut()
        }
    }
}

/// A leading run of elements that satisfy a predicate. See
/// [`StreamingIterator::take_while`].
#[derive(Clone, Debug)]
#[must_use = "streaming iterator adapters do nothing unless advanced"]
pub struct TakeWhile<I, F> {
    it: I,
    f: F,
    done: bool,
}

impl<I, F> StreamingIterator for TakeWhile<I, F>
where
    I: StreamingIterator,
    F: FnMut(&I::Item) -> bool,
{
    type Item = I::Item;

    #[inline]
    fn advance(&mut self) {
        if !self.done {
            self.it.advance();
            if let Some(item) = self.it.get() {
                self.done = !(self.f)(item);
            }
        }
    }

    #[inline]
    fn get(&self) -> Option<&I::Item> {
        if self.done {
            None
        } else {
            self.it.get()
        }
    }

    #[inline]
    fn is_done(&self) -> bool {
        self.done || self.it.is_done()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (
            0,
            if self.done {
                Some(0)
            } else {
                self.it.size_hint().1
            },
        )
    }

    #[inline]
    fn next(&mut self) -> Option<&I::Item> {
        if self.done {
            return None;
        }
        let item = self.it.next()?;
        if (self.f)(item) {
            Some(item)
        } else {
            self.done = true;
            None
        }
    }
}

impl<I, F> StreamingIteratorMut for TakeWhile<I, F>
where
    I: StreamingIteratorMut,
    F: FnMut(&I::Item) -> bool,
{
    #[inline]
    fn get_mut(&mut self) -> Option<&mut I::Item> {
        if self.done {
            None
        } else {
            self.it.get_mut()
        }
    }
}
