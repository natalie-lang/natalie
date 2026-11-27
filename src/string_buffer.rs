// The bytes of a String. `bytes` is null until the first write; after that it
// is a malloc'd block of `capacity + 1` bytes with a NUL after the content.
// string_buffer.hpp mirrors this for C++.

use core::ffi::c_void;

extern "C" {
    fn realloc(address: *mut c_void, size: usize) -> *mut c_void;
    fn memmove(destination: *mut c_void, source: *const c_void, len: usize) -> *mut c_void;
}

#[repr(C)]
pub(crate) struct StringBuffer {
    pub(crate) bytes: *mut u8,
    pub(crate) length: usize,
    pub(crate) capacity: usize,
}

impl StringBuffer {
    // Makes room for at least `capacity` bytes plus the NUL.
    pub(crate) fn reserve(&mut self, capacity: usize) -> bool {
        if !self.bytes.is_null() && capacity <= self.capacity {
            return true;
        }
        let Some(size) = capacity.checked_add(1) else {
            return false;
        };
        let bytes = unsafe { realloc(self.bytes.cast(), size) }.cast::<u8>();
        if bytes.is_null() {
            return false;
        }
        if self.bytes.is_null() {
            unsafe { bytes.write(0) };
        }
        self.bytes = bytes;
        self.capacity = capacity;
        true
    }

    // Grows geometrically so repeated appends stay linear.
    fn reserve_for(&mut self, length: usize) -> bool {
        if !self.bytes.is_null() && length <= self.capacity {
            return true;
        }
        let doubled = self.capacity.saturating_mul(2);
        self.reserve(if doubled > length { doubled } else { length })
    }

    pub(crate) fn terminate(&mut self) {
        unsafe { self.bytes.wrapping_add(self.length).write(0) };
    }

    // Inserts `length` bytes at `at`. The source may point into this buffer.
    pub(crate) fn insert(&mut self, at: usize, source: *const u8, length: usize) -> bool {
        let Some(total) = self.length.checked_add(length) else {
            return false;
        };
        let start = self.bytes as usize;
        let inside = !self.bytes.is_null() && (source as usize) >= start && (source as usize) <= start.wrapping_add(self.capacity);
        let offset = (source as usize).wrapping_sub(start);
        if !self.reserve_for(total) {
            return false;
        }
        let at = if at > self.length { self.length } else { at };
        unsafe {
            memmove(self.bytes.wrapping_add(at).wrapping_add(length).cast(), self.bytes.wrapping_add(at).cast(), self.length.wrapping_sub(at));
        }
        let mut source = if inside { self.bytes.wrapping_add(offset).cast_const() } else { source };
        // A source in the moved tail shifted along with it.
        if inside && offset >= at {
            source = source.wrapping_add(length);
        }
        if length != 0 {
            unsafe { memmove(self.bytes.wrapping_add(at).cast(), source.cast(), length) };
        }
        self.length = total;
        self.terminate();
        true
    }

    pub(crate) fn set(&mut self, source: *const u8, length: usize) -> bool {
        if !self.bytes.is_null() && source as usize >= self.bytes as usize && (source as usize) <= (self.bytes as usize).wrapping_add(self.length) {
            let offset = (source as usize).wrapping_sub(self.bytes as usize);
            unsafe { memmove(self.bytes.cast(), self.bytes.wrapping_add(offset).cast(), length) };
            self.length = length;
            self.terminate();
            return true;
        }
        if !self.reserve(length) {
            return false;
        }
        if length != 0 {
            unsafe { memmove(self.bytes.cast(), source.cast(), length) };
        }
        self.length = length;
        self.terminate();
        true
    }

    pub(crate) fn truncate(&mut self, length: usize) {
        if length < self.length {
            self.length = length;
            self.terminate();
        }
    }
}

/// # Safety
///
/// `buffer` must be a live StringBuffer.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_buffer_reserve(buffer: *mut StringBuffer, capacity: usize) -> bool {
    unsafe { (*buffer).reserve(capacity) }
}

/// # Safety
///
/// `buffer` must be a live StringBuffer and `source` hold `length` bytes.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_buffer_set(buffer: *mut StringBuffer, source: *const u8, length: usize) -> bool {
    unsafe { (*buffer).set(source, length) }
}

/// # Safety
///
/// `buffer` must be a live StringBuffer and `source` hold `length` bytes.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_buffer_insert(buffer: *mut StringBuffer, at: usize, source: *const u8, length: usize) -> bool {
    unsafe { (*buffer).insert(at, source, length) }
}

/// # Safety
///
/// `buffer` must be a live StringBuffer.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_buffer_truncate(buffer: *mut StringBuffer, length: usize) {
    unsafe { (*buffer).truncate(length) };
}
