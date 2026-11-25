// A growable byte buffer allocated outside the Ruby heap.

use core::ffi::c_void;

extern "C" {
    fn realloc(address: *mut c_void, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
}

pub(crate) struct Bytes {
    pub(crate) data: *mut u8,
    pub(crate) length: usize,
    capacity: usize,
    pub(crate) failed: bool,
}

impl Bytes {
    pub(crate) fn new() -> Self {
        Self { data: core::ptr::null_mut(), length: 0, capacity: 0, failed: false }
    }

    pub(crate) fn push(&mut self, byte: u8) {
        if self.length == self.capacity {
            let capacity = if self.capacity == 0 { 64 } else { self.capacity.wrapping_mul(2) };
            let data = unsafe { realloc(self.data.cast(), capacity) }.cast::<u8>();
            if data.is_null() {
                self.failed = true;
                return;
            }
            self.data = data;
            self.capacity = capacity;
        }
        unsafe { self.data.wrapping_add(self.length).write(byte) };
        self.length = self.length.wrapping_add(1);
    }

    pub(crate) fn extend(&mut self, bytes: &[u8]) {
        let mut index = 0;
        while let Some(&byte) = bytes.get(index) {
            self.push(byte);
            index = index.wrapping_add(1);
        }
    }

    pub(crate) fn last(&self) -> Option<u8> {
        if self.length == 0 { None } else { Some(unsafe { self.data.wrapping_add(self.length.wrapping_sub(1)).read() }) }
    }

    pub(crate) fn pop(&mut self) -> u8 {
        let byte = self.last().unwrap_or(0);
        self.length = self.length.saturating_sub(1);
        byte
    }

    pub(crate) fn insert(&mut self, at: usize, byte: u8) {
        self.push(0);
        let mut index = self.length.wrapping_sub(1);
        while index > at {
            let previous = unsafe { self.data.wrapping_add(index.wrapping_sub(1)).read() };
            unsafe { self.data.wrapping_add(index).write(previous) };
            index = index.wrapping_sub(1);
        }
        if at < self.length {
            unsafe { self.data.wrapping_add(at).write(byte) };
        }
    }

    pub(crate) fn reverse_from(&mut self, start: usize) {
        let mut low = start;
        let mut high = self.length;
        while low.wrapping_add(1) < high {
            high = high.wrapping_sub(1);
            let (left, right) = (self.data.wrapping_add(low), self.data.wrapping_add(high));
            unsafe {
                let byte = left.read();
                left.write(right.read());
                right.write(byte);
            }
            low = low.wrapping_add(1);
        }
    }

    pub(crate) fn truncate(&mut self, length: usize) {
        if length < self.length {
            self.length = length;
        }
    }
}

impl Drop for Bytes {
    fn drop(&mut self) {
        unsafe { free(self.data.cast()) };
    }
}
