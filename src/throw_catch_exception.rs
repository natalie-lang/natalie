use crate::{nat_rust_visit_value, read_outcome, RubyExit, RubyResult, Status, Value};
use core::ffi::c_void;

// Both kinds of non-local exit propagate as RubyThrow. A jump uses an
// invocation ID or compiler token, never a Ruby tag visible to Kernel#catch.
#[derive(Clone, Copy)]
pub(crate) enum ThrowData {
    Tagged { tag: Value, value: Value },
    Jump { target: i64, value: Value, is_return: bool },
    Fatal { exception: Value },
}

impl ThrowData {
    fn value(self) -> Value {
        match self {
            Self::Tagged { value, .. } | Self::Jump { value, .. } => value,
            Self::Fatal { exception } => exception,
        }
    }

    fn exit(self) -> RubyExit {
        let cell = crate::gc::allocate_cell::<ThrowCell>(|cell| unsafe {
            core::ptr::addr_of_mut!((*cell).data).write(self);
        });
        RubyExit::Throw(cell.as_ptr() as u64)
    }
}

const _: () = assert!(core::mem::size_of::<ThrowData>() <= 24);
const _: () = assert!(core::mem::align_of::<ThrowData>() <= 8);

const _: () = assert!(!core::mem::needs_drop::<ThrowData>());

/// # Safety
///
/// `data` points to initialized ThrowData, and `visitor` comes from the
/// collector.
pub(crate) unsafe fn nat_rust_trace_throw_data(data: *const ThrowData, visitor: *mut c_void) {
    let data = unsafe { *data };
    if let ThrowData::Tagged { tag, .. } = data {
        unsafe { nat_rust_visit_value(visitor, tag) };
    }
    unsafe { nat_rust_visit_value(visitor, data.value()) };
}

pub(crate) fn catch_tags_equal(tag: Value, candidate: Value) -> RubyResult<bool> {
    let mut payload = 0;
    let status = nat_rust_catch_tags_equal(tag, candidate, &mut payload);
    Ok(read_outcome(status, payload)? != 0)
}

/// # Safety
///
/// The address must identify a live throw cell. The tag and initialized native
/// exception slot must remain valid during tag comparison.
pub(crate) unsafe fn matching_value(jump: u64, tag: Value) -> RubyResult<Option<Value>> {
    let ThrowData::Tagged { tag: thrown_tag, value } = throw_data(jump) else { return Ok(None) };
    Ok(catch_tags_equal(thrown_tag, tag)?.then_some(value))
}

pub(crate) fn new_exit(tag: Value, value: Value) -> RubyExit {
    ThrowData::Tagged { tag, value }.exit()
}

pub(crate) fn jump(target: i64, value: Value, is_return: bool) -> RubyExit {
    ThrowData::Jump { target, value, is_return }.exit()
}

pub(crate) fn fatal(exception: Value) -> RubyExit {
    ThrowData::Fatal { exception }.exit()
}

// A RubyThrow payload always points to an immutable ThrowCell.
pub(crate) fn throw_data(payload: u64) -> ThrowData {
    unsafe { (*(payload as *const ThrowCell)).data }
}

pub(crate) fn matches_jump(payload: u64, point: i64) -> bool {
    matches!(throw_data(payload), ThrowData::Jump { target, .. } if target == point)
}

/// Only the target consumes the jump. All intervening frames propagate
/// the original cell unchanged, including across ensure callbacks.
pub(crate) fn consume_jump(status: Status, payload: &mut u64, point: i64) -> Status {
    if matches!(status, Status::RubyThrow) {
        if let ThrowData::Jump { target, value, .. } = throw_data(*payload) {
            if target == point {
                *payload = value.to_bits();
                return Status::Ok;
            }
        }
    }
    status
}

#[repr(C)]
struct ThrowCell {
    header: crate::gc::CellHeader,
    data: ThrowData,
}

unsafe impl crate::gc::CellType for ThrowCell {
    const KIND: u8 = 11;
}

const _: () = assert!(core::mem::offset_of!(ThrowCell, data) == 8);

/// # Safety
///
/// `jump` must identify a live throw cell.
pub(crate) unsafe fn thrown_value(jump: u64) -> Value {
    throw_data(jump).value()
}

/// BasicObject#equal? and catch-tag matching: identity, except that equal
/// Integers and equal Floats match.
pub(crate) fn nat_rust_catch_tags_equal(tag: Value, candidate: Value, payload: &mut u64) -> Status {
    let tag_integer = crate::integer_methods::is_integer(tag);
    let candidate_integer = crate::integer_methods::is_integer(candidate);
    let equal = if tag_integer && candidate_integer {
        crate::bignum::compare(tag, candidate) == 0
    } else if tag_integer || candidate_integer {
        false
    } else if let (Some(left), Some(right)) = (crate::float_object::float_operand(tag), crate::float_object::float_operand(candidate)) {
        tag.to_bits() == candidate.to_bits() || left == right
    } else {
        tag.to_bits() == candidate.to_bits()
    };
    *payload = u64::from(equal);
    Status::Ok
}
