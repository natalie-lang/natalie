use crate::object::Gc;
use crate::{
    ArrayObject, instance_variables::{SymbolTable},
    nat_rust_visit_cell, RubyResult, Value,
};
use core::ffi::c_void;

// GlobalEnv owns the table and holds the GC lock around each operation.
pub(crate) type LoadedFiles = SymbolTable<()>;

extern "C" {
    fn free(address: *mut c_void);
}

fn features(env: crate::env::EnvRef) -> RubyResult<Gc<ArrayObject>> {
    let value = nat_rust_loaded_features(env)?;
    let Some(array) = Gc::<ArrayObject>::from_value(value) else { crate::abort() };
    Ok(array)
}

/// Claims `name` for require: false if it's already loaded or loading.
pub(crate) fn begin_require(env: crate::env::EnvRef, name: *mut c_void) -> RubyResult<Value> {
    let globals = crate::global_env::global_env();
    if globals.with_files(|table| table.find(name).is_some()) {
        return Ok(Value::from_bool(false));
    }
    let path = nat_rust_loaded_file_string(env, name)?;
    let array = features(env)?;
    let inserted = globals.with_files(|table| table.insert(name, ()).1);
    if inserted {
        array.push(path);
    }
    Ok(Value::from_bool(inserted))
}

/// Releases a require claimed by a file that failed to load.
pub(crate) fn cancel_require(env: crate::env::EnvRef, name: *mut c_void) -> RubyResult<u64> {
    let outcome = (|| {
        crate::global_env::global_env().with_files(|table| table.unlink(name));
        let array = features(env)?;
        unsafe { array.retain(|entry| !nat_rust_loaded_file_matches(name, entry)) };
        Ok(0)
    })();
    outcome
}

/// # Safety
///
/// `table` is null or points to a live table, and `visitor` comes from the
/// collector.
pub(crate) unsafe fn nat_rust_visit_loaded_files(
    table: *const LoadedFiles, visitor: *mut c_void) {
    if let Some(table) = unsafe { table.as_ref() } {
        for entry in table.entries() {
            let name = (*entry).name;
            unsafe { nat_rust_visit_cell(visitor, name) };
        }
    }
}

/// # Safety
///
/// `table` is null or a table this module allocated that nothing uses
/// afterward.
pub(crate) unsafe fn nat_rust_drop_loaded_files(table: *mut LoadedFiles) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

fn nat_rust_loaded_features(env: crate::env::EnvRef) -> RubyResult<Value> {
    crate::read_global(env, c"$\"")
}

fn nat_rust_loaded_file_string(_env: crate::env::EnvRef, name: *mut c_void) -> RubyResult<Value> {
    crate::symbol_object::symbol_to_s(Value::from_bits(name as u64))
}

// Whether a $" entry is a String spelled like the Symbol.
fn nat_rust_loaded_file_matches(name: *mut c_void, entry: Value) -> bool {
    if !crate::object::is_string(entry) {
        return false;
    }
    let name = crate::symbol_object::SymbolRef::expect(name).name();
    crate::string_object::with_string_bytes(entry.to_bits() as *mut c_void, |entry| entry == name)
}
