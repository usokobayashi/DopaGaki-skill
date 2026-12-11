//! Fixed-capacity object pool.
//!
//! All effect/game objects live in pools allocated once at startup. Spawning
//! and retiring an object only flips bookkeeping — no allocation happens per
//! frame, which is the structural lightness the native rewrite is for
//! (the WebView mockup created and discarded DOM/canvas objects per burst).

/// A pool of `T` with a compile-time capacity. Iteration order is stable.
pub struct Pool<T: Default, const N: usize> {
    items: [T; N],
    active: [bool; N],
    active_count: usize,
}

impl<T: Default, const N: usize> Pool<T, N> {
    pub fn new() -> Self {
        Pool {
            items: std::array::from_fn(|_| T::default()),
            active: [false; N],
            active_count: 0,
        }
    }

    /// Take an inactive slot, if any. Returns its index as a stable handle.
    pub fn spawn(&mut self) -> Option<usize> {
        if self.active_count >= N {
            return None;
        }
        for i in 0..N {
            if !self.active[i] {
                self.active[i] = true;
                self.active_count += 1;
                self.items[i] = T::default();
                return Some(i);
            }
        }
        None
    }

    /// Take a slot, reusing `cursor` when the pool is full. This mirrors
    /// the mockup particle pool: a burst never allocates or grows, it
    /// overwrites the oldest-looking slot instead.
    pub fn spawn_or_reuse(&mut self, cursor: usize) -> usize {
        if let Some(idx) = self.spawn() {
            return idx;
        }
        let idx = cursor % N;
        self.items[idx] = T::default();
        idx
    }

    pub fn retire(&mut self, idx: usize) {
        if self.active[idx] {
            self.active[idx] = false;
            self.active_count -= 1;
        }
    }

    pub fn get(&self, idx: usize) -> &T {
        &self.items[idx]
    }

    pub fn get_mut(&mut self, idx: usize) -> &mut T {
        &mut self.items[idx]
    }

    pub fn is_active(&self, idx: usize) -> bool {
        self.active[idx]
    }

    pub fn active_count(&self) -> usize {
        self.active_count
    }

    pub fn clear(&mut self) {
        self.active = [false; N];
        self.active_count = 0;
    }

    /// Visit every active slot mutably.
    pub fn for_each_active_mut(&mut self, mut f: impl FnMut(&mut T)) {
        for i in 0..N {
            if self.active[i] {
                f(&mut self.items[i]);
            }
        }
    }
}

impl<T: Default, const N: usize> Default for Pool<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_retire_reuses_slots_without_growth() {
        let mut pool: Pool<u32, 4> = Pool::new();
        let a = pool.spawn().unwrap();
        let b = pool.spawn().unwrap();
        assert_ne!(a, b);
        *pool.get_mut(a) = 10;
        pool.retire(a);
        let c = pool.spawn().unwrap();
        assert_eq!(c, a, "retired slot is reused");
        assert_eq!(*pool.get(c), 0, "slot resets on spawn");
        assert_eq!(pool.active_count(), 2);
        // Fill up: no more spawns once at capacity.
        pool.spawn().unwrap();
        pool.spawn().unwrap();
        assert!(pool.spawn().is_none());
        pool.clear();
        assert_eq!(pool.active_count(), 0);
    }
}
