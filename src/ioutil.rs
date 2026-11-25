// IO mode string parsing.

#[cfg(target_os = "macos")]
mod open_flags {
    pub(super) const CREATE: i32 = 0x200;
    pub(super) const TRUNCATE: i32 = 0x400;
    pub(super) const APPEND: i32 = 0x8;
}

#[cfg(not(target_os = "macos"))]
mod open_flags {
    pub(super) const CREATE: i32 = 0x40;
    pub(super) const TRUNCATE: i32 = 0x200;
    pub(super) const APPEND: i32 = 0x400;
}

const READ_ONLY: i32 = 0;
const WRITE_ONLY: i32 = 1;
const READ_WRITE: i32 = 2;

// Keep these layouts and values in sync with ioutil.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
pub(crate) enum ReadMode {
    None,
    Binary,
    Text,
}

#[repr(C)]
pub(crate) struct AccessMode {
    flags: i32,
    read_mode: ReadMode,
    // Byte ranges of the external and internal encoding names after the
    // first and second colons. A zero length means the name is absent.
    external_start: usize,
    external_length: usize,
    internal_start: usize,
    internal_length: usize,
    has_external: bool,
    has_internal: bool,
}

fn byte(bytes: *const u8, index: usize) -> u8 {
    unsafe { bytes.wrapping_add(index).read() }
}

// Parses "r", "w+", "rb", "r+t:UTF-8:EUC-JP" and similar. Returns false
// for an invalid access mode.
fn parse(bytes: *const u8, length: usize, mode: &mut AccessMode) -> bool {
    let mut end: usize = 0;
    while end < length && byte(bytes, end) != b':' {
        end = end.wrapping_add(1);
    }
    if end < length {
        let start = end.wrapping_add(1);
        let mut stop = start;
        while stop < length && byte(bytes, stop) != b':' {
            stop = stop.wrapping_add(1);
        }
        mode.has_external = true;
        mode.external_start = start;
        mode.external_length = stop.wrapping_sub(start);
        if stop < length {
            let internal = stop.wrapping_add(1);
            let mut finish = internal;
            while finish < length && byte(bytes, finish) != b':' {
                finish = finish.wrapping_add(1);
            }
            mode.has_internal = true;
            mode.internal_start = internal;
            mode.internal_length = finish.wrapping_sub(internal);
        }
    }
    if end < 1 || end > 3 {
        return false;
    }
    let main = byte(bytes, 0);
    let second = if end > 1 { byte(bytes, 1) } else { 0 };
    let third = if end > 2 { byte(bytes, 2) } else { 0 };
    // "rb+" means the same as "r+b".
    let (access, format) = if second == b'b' || second == b't' { (third, second) } else { (second, third) };
    match format {
        0 => {}
        b'b' => mode.read_mode = ReadMode::Binary,
        b't' => mode.read_mode = ReadMode::Text,
        _ => return false,
    }
    mode.flags = match (main, access) {
        (b'r', 0) => READ_ONLY,
        (b'r', b'+') => READ_WRITE,
        (b'w', 0) => WRITE_ONLY | open_flags::CREATE | open_flags::TRUNCATE,
        (b'w', b'+') => READ_WRITE | open_flags::CREATE | open_flags::TRUNCATE,
        (b'a', 0) => WRITE_ONLY | open_flags::CREATE | open_flags::APPEND,
        (b'a', b'+') => READ_WRITE | open_flags::CREATE | open_flags::APPEND,
        _ => return false,
    };
    true
}

/// # Safety
///
/// The buffer holds `length` readable bytes and `mode` is writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_parse_access_mode(bytes: *const u8, length: usize, mode: *mut AccessMode) -> bool {
    let mut parsed = AccessMode {
        flags: 0,
        read_mode: ReadMode::None,
        external_start: 0,
        external_length: 0,
        internal_start: 0,
        internal_length: 0,
        has_external: false,
        has_internal: false,
    };
    let valid = parse(bytes, length, &mut parsed);
    unsafe { mode.write(parsed) };
    valid
}
