//! Type-stable recycling of arena objects (notes/mem-safe-recycle.md).
//!
//! A `Pool<T>` keeps handles to `T` objects whose creator is done with them, and `take` hands one out again by
//! resetting it in place through `Reuse::reuse`, a safe method that writes every field through its `Cell`. Nothing is
//! ever freed: a pooled block holds a valid `T` from its first allocation until its arena (thread arena or region) is
//! gone, exactly like a block from `P::new`. A handle that is wrongly kept past its creator's `give` therefore reads the
//! next `T` made from the same block (a wrong answer that tests can catch), never memory of another type, a free-list
//! link or a dead block. This replaces the size-class free lists (`free!`, `P::new_recycled`), which wrote a link into
//! the block and then a value of any type of that size, through raw pointers, over memory a stale handle could still
//! name (notes/fix-arena-recycle-uaf.md).
//!
//! Pools are per thread (a `thread_local!` per pooled type) and remember which allocation target they were filled
//! under: a pool hands blocks out only while that same arena or region is current again, and is emptied when a block
//! is given under another one. So a block never outlives its region through a pool: a region is current only while it
//! is alive. `TSRS_ARENA_POISON=1` disables reuse (`give` keeps nothing), so a stale handle keeps reading its old
//! object.

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;

use crate::P;

/// A type whose objects can be reset in place to a new value through `&self`: every field is a `Cell`-like cell, and
/// `reuse` writes all of them.
///
/// Implementations destructure `value` exhaustively (`let Self { a, b } = value;`), so a field added later cannot be
/// left out. `reuse` must not read the object's old state in a way that can fail, and may run while stale shared
/// references to the object exist (they then see the new value, field by field).
pub trait Reuse {
    fn reuse(&self, value: Self);
}

impl<T> Reuse for Cell<T> {
    #[inline]
    fn reuse(&self, value: Self) {
        self.set(value.into_inner());
    }
}

impl<T> Reuse for RefCell<T> {
    /// Replaces the contents (dropping the old ones). Panics if a stale `borrow` of the old contents is still alive:
    /// that is the bug the pool turns into a check instead of undefined behaviour.
    #[inline]
    fn reuse(&self, value: Self) {
        drop(self.replace(value.into_inner()));
    }
}

/// A per-thread free list of `T` objects for `take` to reset and hand out again (see the module docs).
///
/// Meant for a `thread_local!` static, which lives as long as its thread: the list of handles is not freed with the
/// pool (`ManuallyDrop`), so the pool has no destructor and the thread-local access needs no registration check.
pub struct Pool<T: 'static> {
    /// `arena_serial` of the allocation target the handles in `free` were given under (0: none yet).
    arena: Cell<u64>,
    free: RefCell<ManuallyDrop<Vec<P<T>>>>,
}

impl<T: Reuse + 'static> Pool<T> {
    pub const fn new() -> Pool<T> {
        Pool { arena: Cell::new(0), free: RefCell::new(ManuallyDrop::new(Vec::new())) }
    }

    /// A `P<T>` holding `value`: a pooled object reset to it, or a new arena object.
    #[inline]
    pub fn take(&self, value: T) -> P<T> {
        if self.arena.get() == crate::ptr::arena_serial() {
            let pooled = self.free.borrow_mut().pop();
            if let Some(p) = pooled {
                p.reuse(value);
                return p;
            }
        }
        P::new(value)
    }

    /// Gives `p` back for a later `take` on this thread. The caller is done with it: anything that still uses `p`
    /// afterwards sees the object the next `take` makes of it. A double `give` hands the block to two `take`s, which
    /// then share one valid object.
    ///
    /// Kept only if `p` lies in the current allocation target's chunks (the recycling sites give back what they made,
    /// in the same scope, so this is the common case); a block of another arena or region, or a static, is ignored,
    /// so the pool never holds a block whose arena could be freed while the pool's arena is current.
    #[inline]
    pub fn give(&self, p: P<T>) {
        if crate::arena::poison_mode() {
            return;
        }
        let Some(serial) = crate::ptr::arena_serial_if_owned(p.addr()) else {
            return;
        };
        let mut free = self.free.borrow_mut();
        if self.arena.get() != serial {
            free.clear();
            self.arena.set(serial);
        }
        free.push(p);
    }
}

impl<T: Reuse + 'static> Default for Pool<T> {
    fn default() -> Self {
        Pool::new()
    }
}
