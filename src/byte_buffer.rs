// A growable byte buffer allocated outside the Ruby heap.

use alloc::vec::Vec;

pub(crate) struct Bytes {
    bytes: Vec<u8>,
    pub(crate) failed: bool,
}

impl core::ops::Deref for Bytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl core::ops::DerefMut for Bytes {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

impl Bytes {
    pub(crate) fn new() -> Self {
        Self { bytes: Vec::new(), failed: false }
    }

    pub(crate) fn push(&mut self, byte: u8) {
        if self.bytes.try_reserve(1).is_err() {
            self.failed = true;
            return;
        }
        self.bytes.push(byte);
    }

    pub(crate) fn extend(&mut self, bytes: &[u8]) {
        if self.bytes.try_reserve(bytes.len()).is_err() {
            self.failed = true;
            return;
        }
        self.bytes.extend_from_slice(bytes);
    }

    pub(crate) fn extend_zeroed(&mut self, count: usize) {
        if self.failed || self.bytes.try_reserve(count).is_err() {
            self.failed = true;
            return;
        }
        self.bytes.resize(self.bytes.len().wrapping_add(count), 0);
    }

    pub(crate) fn as_ptr(&self) -> *const u8 {
        self.bytes.as_ptr()
    }

    pub(crate) fn as_mut_ptr(&mut self) -> *mut u8 {
        self.bytes.as_mut_ptr()
    }

    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) fn last(&self) -> Option<u8> {
        self.bytes.last().copied()
    }

    pub(crate) fn pop(&mut self) -> u8 {
        self.bytes.pop().unwrap_or(0)
    }

    pub(crate) fn insert(&mut self, at: usize, byte: u8) {
        if self.bytes.try_reserve(1).is_err() {
            self.failed = true;
            return;
        }
        self.bytes.insert(at.min(self.bytes.len()), byte);
    }

    pub(crate) fn reverse_from(&mut self, start: usize) {
        if let Some(tail) = self.bytes.get_mut(start..) {
            tail.reverse();
        }
    }

    pub(crate) fn truncate(&mut self, length: usize) {
        self.bytes.truncate(length);
    }
}
