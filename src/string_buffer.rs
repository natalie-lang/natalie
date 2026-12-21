// A byte buffer with a trailing NUL after the first write.

use alloc::vec::Vec;

const INLINE_CAPACITY: usize = 24; // 23 content bytes and the trailing NUL.

pub(crate) enum StringBuffer {
    Inline { bytes: [u8; INLINE_CAPACITY], len: u8 },
    Heap(Vec<u8>),
}

impl StringBuffer {
    pub(crate) const fn new() -> Self {
        Self::Inline { bytes: [0; INLINE_CAPACITY], len: 0 }
    }

    fn nul_bytes(&self) -> &[u8] {
        match self {
            Self::Inline { bytes, len } => &bytes[..usize::from(*len)],
            Self::Heap(bytes) => bytes,
        }
    }

    fn nul_bytes_mut(&mut self) -> &mut [u8] {
        match self {
            Self::Inline { bytes, len } => &mut bytes[..usize::from(*len)],
            Self::Heap(bytes) => bytes,
        }
    }

    /// Whether anything was ever written (a method's file uses an unwritten
    /// buffer to mean "no source file").
    pub(crate) fn is_allocated(&self) -> bool {
        !self.nul_bytes().is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.nul_bytes().len().saturating_sub(1)
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        let bytes = self.nul_bytes();
        &bytes[..bytes.len().saturating_sub(1)]
    }

    pub(crate) fn capacity(&self) -> usize {
        match self {
            Self::Inline { .. } => INLINE_CAPACITY - 1,
            Self::Heap(bytes) => bytes.capacity().saturating_sub(1),
        }
    }

    /// # Safety
    ///
    /// The caller must initialize every newly included byte before extending
    /// the logical length. The trailing NUL is written here.
    pub(crate) unsafe fn set_initialized_length(&mut self, length: usize) -> bool {
        if length > self.capacity() {
            return false;
        }
        let total = length.wrapping_add(1);
        match self {
            Self::Inline { bytes, len } => {
                bytes[length] = 0;
                *len = total as u8;
            }
            Self::Heap(bytes) => unsafe {
                bytes.as_mut_ptr().add(length).write(0);
                bytes.set_len(total);
            },
        }
        true
    }

    /// The content's address, NUL-terminated; null before the first write.
    pub(crate) fn as_ptr(&self) -> *const u8 {
        if self.is_allocated() {
            self.nul_bytes().as_ptr()
        } else {
            core::ptr::null()
        }
    }

    /// Makes room for at least `capacity` bytes plus the NUL.
    pub(crate) fn reserve(&mut self, capacity: usize) -> bool {
        let Some(total) = capacity.checked_add(1) else { return false };
        match self {
            Self::Inline { len, .. } if total <= INLINE_CAPACITY => {
                *len = (*len).max(1);
            }
            Self::Inline { bytes, len } => {
                let mut heap = Vec::new();
                if heap.try_reserve(total).is_err() {
                    return false;
                }
                heap.extend_from_slice(&bytes[..usize::from((*len).max(1))]);
                *self = Self::Heap(heap);
            }
            Self::Heap(bytes) => {
                if bytes.try_reserve(total.saturating_sub(bytes.len())).is_err() {
                    return false;
                }
            }
        }
        true
    }

    // `total` includes the NUL. Callers reserve before growing.
    fn resize(&mut self, total: usize) {
        match self {
            Self::Inline { len, .. } => *len = total as u8,
            Self::Heap(bytes) => bytes.resize(total, 0),
        }
    }

    /// Sets the content to `size` zero bytes.
    pub(crate) fn resize_zeroed(&mut self, size: usize) -> bool {
        if !self.reserve(size) {
            return false;
        }
        self.resize(size.wrapping_add(1));
        self.nul_bytes_mut().fill(0);
        true
    }

    /// The content, for writing in place.
    pub(crate) fn as_mut_slice(&mut self) -> &mut [u8] {
        let bytes = self.nul_bytes_mut();
        let length = bytes.len().saturating_sub(1);
        &mut bytes[..length]
    }

    pub(crate) fn set_slice(&mut self, source: &[u8]) -> bool {
        self.replace_tail(0, source)
    }

    // Overwrite from start through the terminator without first zeroing
    // the bytes we're about to copy. start is at most the current length.
    fn replace_tail(&mut self, start: usize, source: &[u8]) -> bool {
        let Some(end) = start.checked_add(source.len()) else { return false };
        if !self.reserve(end) {
            return false;
        }
        match self {
            Self::Heap(bytes) => {
                bytes.truncate(start);
                bytes.extend_from_slice(source);
                bytes.push(0);
            }
            Self::Inline { bytes, len } => {
                bytes[start..end].copy_from_slice(source);
                bytes[end] = 0;
                *len = (end + 1) as u8;
            }
        }
        true
    }

    pub(crate) fn insert_slice(&mut self, at: usize, source: &[u8]) -> bool {
        let length = self.len();
        if at >= length {
            return self.replace_tail(length, source);
        }
        let Some(total) = length.checked_add(source.len()) else { return false };
        if !self.reserve(total) {
            return false;
        }
        self.resize(total.wrapping_add(1));
        let bytes = self.nul_bytes_mut();
        let inserted_end = at.wrapping_add(source.len());
        bytes.copy_within(at..length.wrapping_add(1), inserted_end);
        bytes[at..inserted_end].copy_from_slice(source);
        true
    }

    /// Removes the bytes from `start` to `end`.
    pub(crate) fn remove_range(&mut self, start: usize, end: usize) {
        let length = self.len();
        let end = end.min(length);
        if start < end {
            self.nul_bytes_mut().copy_within(end.., start);
            self.resize(length.wrapping_sub(end.wrapping_sub(start)).wrapping_add(1));
        }
    }

    pub(crate) fn truncate(&mut self, length: usize) {
        if length < self.len() {
            self.nul_bytes_mut()[length] = 0;
            self.resize(length.wrapping_add(1));
        }
    }

    pub(crate) fn resize_content(&mut self, length: usize) -> bool {
        let old = self.len();
        if length <= old {
            self.truncate(length);
            return true;
        }
        if !self.reserve(length) {
            return false;
        }
        self.resize(length.wrapping_add(1));
        self.nul_bytes_mut()[old..].fill(0);
        true
    }

    /// Frees the bytes, leaving the buffer unwritten.
    pub(crate) fn release(&mut self) {
        *self = Self::new();
    }
}
