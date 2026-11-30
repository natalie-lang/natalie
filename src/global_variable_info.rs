use crate::{
    nat_rust_visit_cell, nat_rust_visit_value, read_outcome, RubyResult, Value,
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

extern "C" {
    fn abort() -> !;
}

// The native GlobalEnv holds the collector lock during reads, writes, and visits.
pub(crate) unsafe fn read_info(
    env: *mut c_void, info: *mut c_void, ) -> RubyResult<Option<Value>> {
    if info.is_null() {
        return Ok(None);
    }
    let data = global_data(info).cast::<GlobalVariableData>();
    let (hook, stored) = unsafe { ((*data).read_hook, (*data).value) };
    unsafe { hook.read(env, stored) }
}

pub(crate) unsafe fn update_info(
    env: *mut c_void, name: *mut c_void, info: *mut c_void, value: Option<Value>, readonly: bool,
    ) -> RubyResult<()> {
    let data = global_data(info).cast::<GlobalVariableData>();
    let existing_readonly = unsafe { (*data).readonly };
    if !readonly && existing_readonly {
        return nat_rust_raise_global_readonly(env, name).map(|_| ());
    }
    // Changing an existing writable global to read-only is an internal error.
    if readonly && !existing_readonly {
        unsafe { abort() };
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
        let data = global_data(info).cast::<GlobalVariableData>();
        unsafe { (*data).value = Some(value) };
    }
    Ok(())
}

const GLOBAL_VARIABLE_INFO_KIND: u8 = 6;
#[repr(C)]
struct GlobalVariableCell {
    header: crate::gc::CellHeader,
    data: GlobalVariableData,
}

const _: () = assert!(core::mem::offset_of!(GlobalVariableCell, data) == 8);

/// A new GlobalVariableInfo cell for `name`, holding `value` when `present`.
pub(crate) fn allocate_global_info(name: *mut c_void, value: Value, present: bool, readonly: bool) -> *mut c_void {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    const SIZE: usize = core::mem::size_of::<GlobalVariableCell>();
    let _lock = crate::gc::GcLock::new();
    let cell = unsafe { nat_rust_heap_allocate(SIZE) };
    if cell.is_null() {
        unsafe { abort() };
    }
    unsafe {
        cell.write(GLOBAL_VARIABLE_INFO_KIND);
        nat_rust_init_global_data(cell.wrapping_add(core::mem::offset_of!(GlobalVariableCell, data)).cast(), name, value, present, readonly);
    }
    cell.cast()
}

#[no_mangle]
unsafe extern "C" fn nat_rust_init_global_data(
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

pub(crate) unsafe fn nat_rust_visit_global_data(
    data: *const GlobalVariableData, visitor: *mut c_void) -> RubyResult<u64> {
    let outcome = (|| {
        let name = unsafe { (*data).name };
        let value = unsafe { (*data).value };
        let mut detail = 0;
        let status = unsafe { nat_rust_visit_cell(visitor, name, &mut detail) };
        read_outcome(status, detail)?;
        if let Some(value) = value {
            let status = unsafe { nat_rust_visit_value(visitor, value, &mut detail) };
            read_outcome(status, detail)?;
        }
        Ok(0)
    })();
    outcome
}

// object_layout.cpp checks this offset.
fn global_data(info: *mut c_void) -> *mut c_void {
    (info as *const u8).wrapping_add(8) as *mut c_void
}

fn nat_rust_raise_global_readonly(env: *mut c_void, name: *mut c_void) -> RubyResult<u64> {
    let symbol = Value::from_bits(name as u64);
    let outcome: RubyResult<u64> = crate::errors::raise_name_error(
        env, symbol, &[crate::symbol_object::name_part(symbol), crate::errors::Part::Text(b" is a read-only variable")],
    );
    outcome
}

/// Installs the read hook with tag `tag` (see `ReadHook`) on a global.
///
/// # Safety
///
/// `info` is a live GlobalVariableInfo cell.
pub(crate) unsafe fn install_read_hook(info: *mut c_void, tag: u8) {
    unsafe { (*global_data(info).cast::<GlobalVariableData>()).read_hook = ReadHook::from_tag(tag) };
}

/// Installs the write hook with tag `tag` (see `WriteHook`) on a global.
///
/// # Safety
///
/// `info` is a live GlobalVariableInfo cell.
pub(crate) unsafe fn install_write_hook(info: *mut c_void, tag: u8) {
    unsafe { (*global_data(info).cast::<GlobalVariableData>()).write_hook = WriteHook::from_tag(tag) };
}

/// Whether the global can't be assigned from Ruby.
///
/// # Safety
///
/// `info` is a live GlobalVariableInfo cell.
pub(crate) unsafe fn is_readonly(info: *mut c_void) -> bool {
    unsafe { (*global_data(info).cast::<GlobalVariableData>()).readonly }
}
