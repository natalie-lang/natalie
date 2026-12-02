use crate::{nat_rust_visit_cell, nat_rust_visit_value, RubyResult, Value};
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

mod read_hooks;
mod write_hooks;
use read_hooks::ReadHook;
use write_hooks::WriteHook;

// Global cells are shared between threads, so the fields that change after
// creation are atomics. `present` only goes from false to true, after `value`.
pub(crate) struct GlobalVariableData {
    name: *mut c_void,
    value: AtomicU64,
    present: AtomicBool,
    readonly: bool,
    read_hook: AtomicU8,
    write_hook: AtomicU8,
}

impl GlobalVariableData {
    fn value(&self) -> Option<Value> {
        self.present.load(Ordering::Acquire).then(|| Value::from_bits(self.value.load(Ordering::Relaxed)))
    }

    fn set_value(&self, value: Value) {
        self.value.store(value.to_bits(), Ordering::Relaxed);
        self.present.store(true, Ordering::Release);
    }
}

const _: () = assert!(core::mem::size_of::<GlobalVariableData>() <= 32);
const _: () = assert!(core::mem::align_of::<GlobalVariableData>() <= 8);

pub(crate) fn read_info(env: crate::env::EnvRef, info: Option<GlobalRef>) -> RubyResult<Option<Value>> {
    let Some(info) = info else { return Ok(None) };
    let data = data(&info);
    ReadHook::from_tag(data.read_hook.load(Ordering::Relaxed)).read(env, data.value())
}

pub(crate) fn update_info(
    env: crate::env::EnvRef,
    name: *mut c_void,
    info: GlobalRef,
    value: Option<Value>,
    readonly: bool,
) -> RubyResult<()> {
    let data = data(&info);
    let existing_readonly = data.readonly;
    if !readonly && existing_readonly {
        return nat_rust_raise_global_readonly(env, name).map(|_| ());
    }
    // Changing an existing writable global to read-only is an internal error.
    if readonly && !existing_readonly {
        crate::abort();
    }
    let Some(value) = value else { return Ok(()) };
    let value = WriteHook::from_tag(data.write_hook.load(Ordering::Relaxed)).write(env, data.name, value)?;
    data.set_value(value);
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
unsafe fn nat_rust_init_global_data(data: *mut GlobalVariableData, name: *mut c_void, value: Value, present: bool, readonly: bool) {
    unsafe {
        data.write(GlobalVariableData {
            name,
            value: AtomicU64::new(value.to_bits()),
            present: AtomicBool::new(present),
            readonly,
            read_hook: AtomicU8::new(0),
            write_hook: AtomicU8::new(0),
        })
    };
}

/// # Safety
///
/// `data` points to initialized GlobalVariableData, and `visitor` comes from
/// the collector.
pub(crate) unsafe fn nat_rust_visit_global_data(data: *const GlobalVariableData, visitor: *mut c_void) {
    let name = unsafe { (*data).name };
    let value = unsafe { (*data).value() };
    unsafe { nat_rust_visit_cell(visitor, name) };
    if let Some(value) = value {
        unsafe { nat_rust_visit_value(visitor, value) };
    }
}

fn data(info: &GlobalRef) -> &GlobalVariableData {
    unsafe { &(*info.as_ptr()).data }
}

fn nat_rust_raise_global_readonly(env: crate::env::EnvRef, name: *mut c_void) -> RubyResult<u64> {
    let symbol = Value::from_bits(name as u64);
    let outcome: RubyResult<u64> = crate::errors::raise_name_error(
        env,
        symbol,
        &[crate::symbol_object::name_part(symbol), crate::errors::Part::Text(b" is a read-only variable")],
    );
    outcome
}

/// Installs the read hook with tag `tag` (see `ReadHook`) on a global.
pub(crate) fn install_read_hook(info: GlobalRef, tag: u8) {
    data(&info).read_hook.store(tag, Ordering::Relaxed);
}

/// Installs the write hook with tag `tag` (see `WriteHook`) on a global.
pub(crate) fn install_write_hook(info: GlobalRef, tag: u8) {
    data(&info).write_hook.store(tag, Ordering::Relaxed);
}

/// Whether the global can't be assigned from Ruby.
pub(crate) fn is_readonly(info: GlobalRef) -> bool {
    data(&info).readonly
}
