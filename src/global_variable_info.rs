use crate::{
    nat_rust_visit_cell, nat_rust_visit_value, RubyResult, Value,
};
use core::ffi::c_void;

mod read_hooks;
mod write_hooks;
use read_hooks::ReadHook;
use write_hooks::WriteHook;

pub(crate) struct GlobalVariableData {
    name: *mut c_void,
    value: Option<Value>,
    readonly: bool,
    read_hook: ReadHook,
    write_hook: WriteHook,
}

const _: () = assert!(core::mem::size_of::<GlobalVariableData>() <= 32);
const _: () = assert!(core::mem::align_of::<GlobalVariableData>() <= 8);


// The native GlobalEnv holds the collector lock during reads, writes, and visits.
pub(crate) fn read_info(
    env: crate::env::EnvRef, info: Option<GlobalRef>, ) -> RubyResult<Option<Value>> {
    let Some(info) = info else { return Ok(None) };
    let data = global_data(info);
    let (hook, stored) = unsafe { ((*data).read_hook, (*data).value) };
    hook.read(env, stored)
}

/// # Safety
///
/// `env` is live, and `name` is a live Symbol naming the global that `info`
/// describes.
pub(crate) unsafe fn update_info(
    env: crate::env::EnvRef, name: *mut c_void, info: GlobalRef, value: Option<Value>, readonly: bool,
    ) -> RubyResult<()> {
    let data = global_data(info);
    let existing_readonly = unsafe { (*data).readonly };
    if !readonly && existing_readonly {
        return nat_rust_raise_global_readonly(env, name).map(|_| ());
    }
    // Changing an existing writable global to read-only is an internal error.
    if readonly && !existing_readonly {
        crate::abort();
    }
    let Some(value) = value else { return Ok(()) };
    let hook = unsafe { (*data).write_hook };
    if matches!(hook, WriteHook::None) {
        unsafe { (*data).value = Some(value) };
    } else {
        let original_name = unsafe { (*data).name };
        let value = unsafe { hook.write(env, original_name, value) }?;
        // The callback may run GC or change aliases. Keep using the cell
        // address across the callback rather than retaining its interior address.
        let data = global_data(info);
        unsafe { (*data).value = Some(value) };
    }
    Ok(())
}

const GLOBAL_VARIABLE_INFO_KIND: u8 = 6;
#[repr(C)]
pub(crate) struct GlobalVariableCell {
    header: crate::gc::CellHeader,
    data: GlobalVariableData,
}

unsafe impl crate::gc::CellType for GlobalVariableCell {
    const KIND: u8 = GLOBAL_VARIABLE_INFO_KIND;
}

/// A live GlobalVariableInfo cell.
pub(crate) type GlobalRef = crate::gc::CellRef<GlobalVariableCell>;

const _: () = assert!(core::mem::offset_of!(GlobalVariableCell, data) == 8);

/// A new GlobalVariableInfo cell for `name`, holding `value` when `present`.
pub(crate) fn allocate_global_info(name: *mut c_void, value: Value, present: bool, readonly: bool) -> GlobalRef {
    const SIZE: usize = core::mem::size_of::<GlobalVariableCell>();
    let _lock = crate::gc::GcLock::new();
    let cell = crate::gc::nat_rust_heap_allocate(SIZE);
    if cell.is_null() {
        crate::abort();
    }
    unsafe {
        cell.write(GLOBAL_VARIABLE_INFO_KIND);
        nat_rust_init_global_data(core::ptr::addr_of_mut!((*cell.cast::<GlobalVariableCell>()).data), name, value, present, readonly);
    }
    unsafe { GlobalRef::new_unchecked(cell.cast()) }
}

/// # Safety
///
/// `data` points to writable, uninitialized GlobalVariableData storage, and
/// `name` is a live Symbol.
unsafe fn nat_rust_init_global_data(
    data: *mut GlobalVariableData, name: *mut c_void, value: Value, present: bool, readonly: bool,
) {
    unsafe {
        data.write(GlobalVariableData {
            name,
            value: present.then_some(value),
            readonly,
            read_hook: ReadHook::None,
            write_hook: WriteHook::None,
        })
    };
}

/// # Safety
///
/// `data` points to initialized GlobalVariableData, and `visitor` comes from
/// the collector.
pub(crate) unsafe fn nat_rust_visit_global_data(
    data: *const GlobalVariableData, visitor: *mut c_void) {
    let name = unsafe { (*data).name };
    let value = unsafe { (*data).value };
    unsafe { nat_rust_visit_cell(visitor, name) };
    if let Some(value) = value {
        unsafe { nat_rust_visit_value(visitor, value) };
    }
}

fn global_data(info: GlobalRef) -> *mut GlobalVariableData {
    unsafe { core::ptr::addr_of_mut!((*info.as_ptr()).data) }
}

fn nat_rust_raise_global_readonly(env: crate::env::EnvRef, name: *mut c_void) -> RubyResult<u64> {
    let symbol = Value::from_bits(name as u64);
    let outcome: RubyResult<u64> = crate::errors::raise_name_error(
        env, symbol, &[crate::symbol_object::name_part(symbol), crate::errors::Part::Text(b" is a read-only variable")],
    );
    outcome
}

/// Installs the read hook with tag `tag` (see `ReadHook`) on a global.
pub(crate) fn install_read_hook(info: GlobalRef, tag: u8) {
    unsafe { (*global_data(info)).read_hook = ReadHook::from_tag(tag) };
}

/// Installs the write hook with tag `tag` (see `WriteHook`) on a global.
pub(crate) fn install_write_hook(info: GlobalRef, tag: u8) {
    unsafe { (*global_data(info)).write_hook = WriteHook::from_tag(tag) };
}

/// Whether the global can't be assigned from Ruby.
pub(crate) fn is_readonly(info: GlobalRef) -> bool {
    unsafe { (*global_data(info)).readonly }
}
