use crate::{nat_rust_visit_value, read_outcome, RubyExit, RubyResult, Status, Value};
use core::ffi::c_void;

// The native cell supplies aligned inline storage and its GC header.
pub(crate) struct ThrowData {
    tag: Value,
    value: Option<Value>,
}

const _: () = assert!(core::mem::size_of::<ThrowData>() <= 24);
const _: () = assert!(core::mem::align_of::<ThrowData>() <= 8);

const _: () = assert!(!core::mem::needs_drop::<ThrowData>());

/// # Safety
///
/// `data` points to initialized ThrowData, and `visitor` comes from the
/// collector.
pub(crate) unsafe fn nat_rust_trace_throw_data(data: *const ThrowData, visitor: *mut c_void) {
    let data = unsafe { &*data };
    unsafe { nat_rust_visit_value(visitor, data.tag) };
    if let Some(value) = data.value {
        return unsafe { nat_rust_visit_value(visitor, value) };
    }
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
    let data = unsafe { &(*(jump as *const ThrowCell)).data };
    if catch_tags_equal(data.tag, tag)? {
        Ok(Some(data.value.unwrap_or(Value::NIL)))
    } else {
        Ok(None)
    }
}

pub(crate) fn new_exit(tag: Value, value: Value) -> RubyResult<RubyExit> {
    let cell = crate::gc::nat_rust_heap_allocate(THROW_CATCH_SIZE);
    if cell.is_null() {
        crate::abort();
    }
    unsafe {
        cell.write(THROW_CATCH_KIND);
        core::ptr::addr_of_mut!((*cell.cast::<ThrowCell>()).data).write(ThrowData { tag, value: Some(value) });
    }
    Ok(RubyExit::Throw(cell as u64))
}

#[repr(C)]
struct ThrowCell {
    header: crate::gc::CellHeader,
    data: ThrowData,
}

const _: () = assert!(core::mem::offset_of!(ThrowCell, data) == 8);

/// # Safety
///
/// `jump` must identify a live throw cell.
pub(crate) unsafe fn thrown_value(jump: u64) -> Value {
    unsafe { (*(jump as *const ThrowCell)).data.value }.unwrap_or(Value::NIL)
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

const THROW_CATCH_KIND: u8 = 11;
const THROW_CATCH_SIZE: usize = core::mem::size_of::<ThrowCell>();
