// The word layout matches nat_llvm_pack and nat_llvm_unpack. Heap values
// carry an address whose lifetime is managed by Natalie's collector.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct Value(u64);

impl Value {
    const FALSE: Self = Self(0);
    const TRUE: Self = Self(20);
    pub(crate) const NIL: Self = Self(4);
    pub(crate) const NEGATIVE_ONE: Self = Self(u64::MAX);

    pub(crate) fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    // The caller must supply a number within the positive fixnum range.
    pub(crate) fn from_nonnegative_fixnum(number: usize) -> Self {
        Self::from_fixnum(number as i64)
    }

    // The caller must supply a number within the signed fixnum range.
    pub(crate) fn from_fixnum(number: i64) -> Self {
        Self(((number as u64) << 1) | 1)
    }

    pub(crate) fn to_bits(self) -> u64 {
        self.0
    }

    pub(crate) fn is_truthy(self) -> bool {
        self.0 != Self::FALSE.0 && !self.is_nil()
    }

    pub(crate) fn is_nil(self) -> bool {
        self.0 == Self::NIL.0
    }

    pub(crate) fn is_true(self) -> bool {
        self.0 == Self::TRUE.0
    }

    pub(crate) fn as_fixnum(self) -> Option<i64> {
        (self.0 & 1 != 0).then_some((self.0 as i64) >> 1)
    }
}
