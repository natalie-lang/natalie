// Directive parsing for Array#pack and String#unpack.

// Keep these layouts and values in sync with array_packer/tokenizer.hpp.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Endianness {
    Native,
    Little,
    Big,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct PackToken {
    pub(crate) directive: i8,
    pub(crate) count: i32,
    pub(crate) star: bool,
    pub(crate) native_size: bool,
    pub(crate) unknown: bool,
    pub(crate) endianness: Endianness,
    // A modifier that only integer directives accept, or zero.
    pub(crate) misplaced_modifier: i8,
}

pub(crate) struct Directives {
    bytes: *const u8,
    length: usize,
    index: usize,
}

impl Directives {
    /// # Safety
    ///
    /// The buffer holds `length` readable bytes while the directives are read.
    pub(crate) unsafe fn new(bytes: *const u8, length: usize) -> Self {
        Self { bytes, length, index: 0 }
    }

    pub(crate) fn next_token(&mut self) -> Option<PackToken> {
        next_token(self)
    }

    fn at(&self, index: usize) -> i8 {
        if index >= self.length {
            return 0;
        }
        (unsafe { self.bytes.wrapping_add(index).read() }) as i8
    }

    fn next(&mut self) -> i8 {
        if self.index >= self.length {
            return 0;
        }
        self.index = self.index.wrapping_add(1);
        self.at(self.index)
    }

    // Skips whitespace and comments before the next directive.
    fn current(&mut self) -> i8 {
        let mut byte = self.at(self.index);
        while self.index < self.length && matches!(byte as u8, b' ' | b'\t' | b'\n' | b'\x0B' | b'\x0C' | b'\r') {
            self.index = self.index.wrapping_add(1);
            byte = self.at(self.index);
        }
        if byte == b'#' as i8 {
            while byte != 0 && byte != b'\n' as i8 {
                self.index = self.index.wrapping_add(1);
                byte = self.at(self.index);
            }
            if byte == b'\n' as i8 {
                self.index = self.index.wrapping_add(1);
                byte = self.at(self.index);
            }
        }
        byte
    }
}

fn accepts_modifiers(directive: i8) -> bool {
    matches!(directive as u8, b'i' | b'I' | b'j' | b'J' | b'l' | b'L' | b'q' | b'Q' | b's' | b'S')
}

fn apply_modifier(token: &mut PackToken, modifier: i8) {
    if !accepts_modifiers(token.directive) {
        token.misplaced_modifier = modifier;
    }
}

fn apply_endianness(token: &mut PackToken, modifier: i8) -> bool {
    let endianness = match modifier as u8 {
        b'>' => Endianness::Big,
        b'<' => Endianness::Little,
        _ => return false,
    };
    apply_modifier(token, modifier);
    token.endianness = endianness;
    true
}

fn next_token(directives: &mut Directives) -> Option<PackToken> {
    let directive = directives.current();
    let mut token = PackToken {
        directive,
        count: -1,
        star: false,
        native_size: false,
        unknown: false,
        endianness: Endianness::Native,
        misplaced_modifier: 0,
    };
    if directive == 0 {
        if directives.index >= directives.length {
            return None;
        }
        // A null byte inside the directives is an unknown directive, so the
        // caller can raise its own ArgumentError.
        directives.index = directives.index.wrapping_add(1);
        token.unknown = true;
        return Some(token);
    }

    let mut modifier = directives.next();
    if apply_endianness(&mut token, modifier) {
        modifier = directives.next();
    }
    if modifier == b'_' as i8 || modifier == b'!' as i8 {
        apply_modifier(&mut token, modifier);
        token.native_size = true;
        modifier = directives.next();
    }
    if apply_endianness(&mut token, modifier) {
        modifier = directives.next();
    }
    if (modifier as u8).is_ascii_digit() {
        let mut count: i32 = 0;
        while (modifier as u8).is_ascii_digit() {
            count = count.wrapping_mul(10).wrapping_add((modifier as u8).wrapping_sub(b'0') as i32);
            modifier = directives.next();
        }
        token.count = count;
    }
    if modifier == b'*' as i8 {
        directives.next();
        token.star = true;
    }
    Some(token)
}

/// Parse the next directive. Returns false when no directives remain.
///
/// # Safety
///
/// The buffer holds `length` readable bytes. `index` and `token` are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_next_pack_token(
    bytes: *const u8, length: usize, index: *mut usize, token: *mut PackToken,
) -> bool {
    let mut directives = Directives { bytes, length, index: unsafe { *index } };
    let next = next_token(&mut directives);
    unsafe { index.write(directives.index) };
    match next {
        Some(next) => {
            unsafe { token.write(next) };
            true
        }
        None => false,
    }
}
