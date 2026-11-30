// The bytes of a String. Empty until the first write; after that it holds
// the content followed by a NUL.

use alloc::vec::Vec;

#[repr(C)]
pub(crate) struct StringBuffer {
    bytes: Vec<u8>,
}

const _: () = assert!(core::mem::size_of::<StringBuffer>() == 24);

impl StringBuffer {
    pub(crate) const fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    /// Whether anything was ever written (a method's file uses an unwritten
    /// buffer to mean "no source file").
    pub(crate) fn is_allocated(&self) -> bool {
        !self.bytes.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.bytes.len().saturating_sub(1)
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        let length = self.len();
        &self.bytes[..length]
    }

    /// The content's address, NUL-terminated; null before the first write.
    pub(crate) fn as_ptr(&self) -> *const u8 {
        if self.bytes.is_empty() { core::ptr::null() } else { self.bytes.as_ptr() }
    }

    /// Makes room for at least `capacity` bytes plus the NUL.
    pub(crate) fn reserve(&mut self, capacity: usize) -> bool {
        let Some(total) = capacity.checked_add(1) else {
            return false;
        };
        if self.bytes.try_reserve(total.saturating_sub(self.bytes.len())).is_err() {
            return false;
        }
        if self.bytes.is_empty() {
            self.bytes.push(0);
        }
        true
    }

    /// Sets the content to `size` zero bytes.
    pub(crate) fn resize_zeroed(&mut self, size: usize) -> bool {
        if !self.reserve(size) {
            return false;
        }
        self.bytes.clear();
        self.bytes.resize(size.wrapping_add(1), 0);
        true
    }

    /// The content, for writing in place.
    pub(crate) fn as_mut_slice(&mut self) -> &mut [u8] {
        let length = self.len();
        &mut self.bytes[..length]
    }

    pub(crate) fn set_slice(&mut self, source: &[u8]) -> bool {
        if !self.reserve(source.len()) {
            return false;
        }
        self.bytes.clear();
        self.bytes.extend_from_slice(source);
        self.bytes.push(0);
        true
    }

    pub(crate) fn insert_slice(&mut self, at: usize, source: &[u8]) -> bool {
        let Some(total) = self.len().checked_add(source.len()) else {
            return false;
        };
        if !self.reserve(total) {
            return false;
        }
        let at = at.min(self.len());
        self.bytes.splice(at..at, source.iter().copied());
        true
    }

    // The offset of `source` in the content, if it points inside it.
    fn offset_of(&self, source: *const u8) -> Option<usize> {
        let offset = (source as usize).wrapping_sub(self.bytes.as_ptr() as usize);
        (!self.bytes.is_empty() && offset <= self.len()).then_some(offset)
    }

    /// Inserts `length` bytes at `at`. The source may point into this buffer.
    ///
    /// # Safety
    ///
    /// `source` points to `length` readable bytes.
    pub(crate) unsafe fn insert(&mut self, at: usize, source: *const u8, length: usize) -> bool {
        if let Some(offset) = self.offset_of(source) {
            let copy: Vec<u8> = self.bytes[offset..offset.wrapping_add(length)].to_vec();
            return self.insert_slice(at, &copy);
        }
        let source = if length == 0 { &[][..] } else { unsafe { core::slice::from_raw_parts(source, length) } };
        self.insert_slice(at, source)
    }

    /// Replaces the content with `length` bytes. The source may point into
    /// this buffer.
    ///
    /// # Safety
    ///
    /// `source` points to `length` readable bytes.
    pub(crate) unsafe fn set(&mut self, source: *const u8, length: usize) -> bool {
        if let Some(offset) = self.offset_of(source) {
            self.bytes.copy_within(offset..offset.wrapping_add(length), 0);
            self.bytes.truncate(length);
            self.bytes.push(0);
            return true;
        }
        let source = if length == 0 { &[][..] } else { unsafe { core::slice::from_raw_parts(source, length) } };
        self.set_slice(source)
    }

    /// Removes the bytes from `start` to `end`.
    pub(crate) fn remove_range(&mut self, start: usize, end: usize) {
        let end = end.min(self.len());
        if start < end {
            self.bytes.drain(start..end);
        }
    }

    pub(crate) fn truncate(&mut self, length: usize) {
        if length < self.len() {
            self.bytes.truncate(length);
            self.bytes.push(0);
        }
    }

    /// Frees the bytes, leaving the buffer unwritten.
    pub(crate) fn release(&mut self) {
        self.bytes = Vec::new();
    }
}
