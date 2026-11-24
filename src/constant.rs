use crate::{
    instance_variables::{allocate, SymbolTable},
    nat_rust_append_symbol, nat_rust_visit_cell, nat_rust_visit_value, read_outcome, write_outcome,
    RubyResult, Status,
};
use crate::value::Value;
use core::ffi::c_void;
use core::ptr::null_mut;

// The module owns this pointer and holds the collector lock for table access.
// Table nodes borrow constant cells owned by the Ruby heap.
pub(crate) type Constants = SymbolTable<*mut c_void>;

extern "C" {
    fn free(address: *mut c_void);
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_drop(table: *mut Constants) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_copy(source: *const Constants) -> *mut Constants {
    unsafe { source.as_ref() }.map_or(null_mut(), |source| allocate(source.copy()))
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_get(
    table: *const Constants,
    name: *mut c_void,
) -> *mut c_void {
    let Some(table) = (unsafe { table.as_ref() }) else { return null_mut() };
    let entry = table.find(name);
    unsafe { entry.as_ref() }.map_or(null_mut(), |entry| entry.value)
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_set(
    owner: *mut *mut Constants,
    name: *mut c_void,
    constant: *mut c_void,
) {
    if unsafe { owner.read() }.is_null() {
        unsafe { owner.write(allocate(Constants::new(32))) };
    }
    let (entry, inserted) = unsafe { (*owner.read()).insert(name, constant) };
    if !inserted {
        unsafe { (*entry).value = constant };
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_const_table_remove(table: *mut Constants, name: *mut c_void) {
    if let Some(table) = unsafe { table.as_mut() } {
        unsafe { free(table.unlink(name).cast()) };
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_append_constant_table_names(
    table: *const Constants,
    result: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for entry in table.entries() {
        let name = unsafe { (*entry).name };
        let status = unsafe { nat_rust_append_symbol(result, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_constant_table(
    table: *const Constants,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for entry in table.entries() {
        let (name, constant) = unsafe { ((*entry).name, (*entry).value) };
        let status = unsafe { nat_rust_visit_cell(visitor, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        let status = unsafe { nat_rust_visit_cell(visitor, constant, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}

enum ConstantEntry {
    Value(Value),
    Autoload { block: *mut c_void, path: *mut c_void },
}

// C++ provides inline storage and the collector's Cell header.
pub(crate) struct ConstantData {
    name: *mut c_void,
    entry: ConstantEntry,
    is_private: bool,
    is_deprecated: bool,
}

const _: () = assert!(core::mem::size_of::<ConstantData>() <= 40);
const _: () = assert!(core::mem::align_of::<ConstantData>() <= 8);

impl ConstantData {
    fn new(name: *mut c_void, entry: ConstantEntry) -> Self {
        Self {
            name,
            entry,
            is_private: false,
            is_deprecated: false,
        }
    }
}

// These entry points borrow the initialized payload in the owning Cell. The
// constructors instead receive uninitialized storage with the size and
// alignment checked above. The C++ destructor drops the payload exactly once.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_constant(
    data: *mut ConstantData,
    name: *mut c_void,
    value: u64,
) {
    unsafe { data.write(ConstantData::new(name, ConstantEntry::Value(Value::from_bits(value)))) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_autoload(
    data: *mut ConstantData,
    name: *mut c_void,
    block: *mut c_void,
    path: *mut c_void,
) {
    unsafe { data.write(ConstantData::new(name, ConstantEntry::Autoload { block, path })) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_constant(data: *mut ConstantData) {
    unsafe { data.drop_in_place() };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_name(data: *const ConstantData) -> *mut c_void {
    unsafe { (*data).name }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_value(
    data: *const ConstantData,
    result: *mut u64,
) -> bool {
    if let ConstantEntry::Value(value) = unsafe { &(*data).entry } {
        unsafe { result.write(value.to_bits()) };
        return true;
    }
    false
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_is_private(data: *const ConstantData) -> bool {
    unsafe { (*data).is_private }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_set_private(data: *mut ConstantData, private: bool) {
    unsafe { (*data).is_private = private };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_is_deprecated(data: *const ConstantData) -> bool {
    unsafe { (*data).is_deprecated }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_set_deprecated(
    data: *mut ConstantData,
    deprecated: bool,
) {
    unsafe { (*data).is_deprecated = deprecated };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_needs_load(
    data: *const ConstantData,
    has_native_fn: bool,
) -> bool {
    match unsafe { &(*data).entry } {
        ConstantEntry::Value(_) => false,
        ConstantEntry::Autoload { block, .. } => has_native_fn || !block.is_null(),
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_path(data: *const ConstantData) -> *mut c_void {
    match unsafe { &(*data).entry } {
        ConstantEntry::Value(_) => core::ptr::null_mut(),
        ConstantEntry::Autoload { path, .. } => *path,
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_constant_block(data: *const ConstantData) -> *mut c_void {
    match unsafe { &(*data).entry } {
        ConstantEntry::Value(_) => core::ptr::null_mut(),
        ConstantEntry::Autoload { block, .. } => *block,
    }
}

extern "C" {
    fn nat_rust_remove_autoload(
        load: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_run_autoload(
        load: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_restore_autoload(
        load: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The initialized payload and its children stay live during the C++ visitor
/// callbacks. The visitor and outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_constant(
    data: *const ConstantData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status =
        unsafe { nat_rust_visit_cell(visitor, data.name, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    match data.entry {
        ConstantEntry::Value(value) => unsafe {
            nat_rust_visit_value(visitor, value, native_exception, payload)
        },
        ConstantEntry::Autoload { block, path } => {
            let status =
                unsafe { nat_rust_visit_cell(visitor, path, native_exception, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
            unsafe { nat_rust_visit_cell(visitor, block, native_exception, payload) }
        }
    }
}

/// # Safety
///
/// The caller supplies a live autoload context, its initialized native exception
/// slot, and writable outcome storage. The bridge captures exceptions.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_autoload(
    load: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = || -> RubyResult<u64> {
        let mut detail = 0;
        // Recursive lookup must no longer see this registration.
        let status = unsafe { nat_rust_remove_autoload(load, native_exception, &mut detail) };
        read_outcome(status, detail)?;

        let status = unsafe { nat_rust_run_autoload(load, native_exception, &mut detail) };
        let result = read_outcome(status, detail);
        if result.is_err() {
            let status = unsafe { nat_rust_restore_autoload(load, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
        result
    }();
    unsafe { write_outcome(result, payload) }
}
