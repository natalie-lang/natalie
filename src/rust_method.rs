// Ruby methods bound directly to Rust with `gen.rust_binding` in
// lib/natalie/compiler/binding_gen.rb. The generated C++ wrapper checks the
// arity, pops the declared keywords, rejects unknown ones, and calls the
// exported function with the argument frame and a keyword array.

use crate::Value;
use core::ffi::c_void;

// Keep this layout in sync with Rust::Keyword in rust_runtime.hpp.
#[repr(C)]
pub(crate) struct Keyword {
    value: Value,
    given: bool,
}

impl Keyword {
    pub(crate) const MISSING: Keyword = Keyword { value: Value::NIL, given: false };

    pub(crate) fn new(value: Value, given: bool) -> Self {
        Keyword { value, given }
    }
}

// The positional arguments of one call.
#[derive(Clone, Copy)]
pub(crate) struct MethodArgs<'a> {
    frame: Option<&'a crate::args::NativeArgs>,
}

impl<'a> MethodArgs<'a> {
    /// No arguments.
    pub(crate) fn empty() -> Self {
        Self { frame: None }
    }

    pub(crate) fn new(frame: &'a crate::args::NativeArgs) -> Self {
        Self { frame: Some(frame) }
    }

    // The frame's start, length, and keyword flag; an empty window for none.
    fn window(&self) -> (usize, usize, bool) {
        self.frame.map_or((0, 0, false), |frame| frame.window())
    }

    pub(crate) fn len(&self) -> usize {
        self.window().1
    }

    /// The arguments in place on the argument stack and their count. The
    /// pointer is valid until the stack next grows.
    pub(crate) fn values(&self) -> (*const Value, usize) {
        let (start, count, _) = self.window();
        let stack = unsafe { &*crate::args::nat_rust_current_arg_stack() };
        (stack.data_pointer().wrapping_add(start), count)
    }

    // Missing arguments read as nil.
    pub(crate) fn get(&self, index: usize) -> Value {
        self.frame.map_or(Value::NIL, |frame| frame.value(index))
    }
}

// The declared keywords, in the order the binding lists them.
#[derive(Clone, Copy)]
pub(crate) struct Keywords {
    values: *const Keyword,
}

impl Keywords {
    // None when the caller didn't pass the keyword.
    pub(crate) fn get(&self, index: usize) -> Option<Value> {
        if self.values.is_null() {
            return None;
        }
        let keyword = unsafe { &*self.values.wrapping_add(index) };
        keyword.given.then_some(keyword.value)
    }
}

pub(crate) type MethodBody = for<'a> fn(crate::env::EnvRef, Value, MethodArgs<'a>, Keywords, crate::Block<'a>) -> crate::RubyResult<Value>;

// Exports a method body, a function or non-capturing closure. The body
// receives the environment, the receiver, the arguments, the keywords, and
// the block.
macro_rules! rust_method {
    ($export:ident, $body:expr) => {
        /// # Safety
        ///
        /// The environment, receiver, argument frame, keyword array, and block
        /// are live. Both outcome slots are writable.
        #[no_mangle]
        pub(crate) unsafe extern "C" fn $export(
            env: crate::env::EnvRef,
            receiver: crate::Value,
            frame: *const core::ffi::c_void,
            keywords: *const crate::rust_method::Keyword,
            block: Option<crate::block::BlockRef>,
            payload: &mut u64,
        ) -> crate::Status {
            let body: crate::rust_method::MethodBody = $body;
            let args = unsafe { crate::rust_method::MethodArgs::from_frame(frame) };
            let keywords = unsafe { crate::rust_method::Keywords::from_raw(keywords) };
            let block = unsafe { crate::Block::new(env, block) };
            crate::write_value_outcome(body(env, receiver, args, keywords, block), payload)
        }
    };
}

pub(crate) use rust_method;

impl<'a> MethodArgs<'a> {
    /// # Safety
    ///
    /// `frame` is null or a live argument frame on the current fiber for `'a`.
    pub(crate) unsafe fn from_frame(frame: *const c_void) -> Self {
        Self { frame: (!frame.is_null()).then(|| unsafe { crate::args::frame(frame) }) }
    }

    /// The frame, or None for no arguments.
    pub(crate) fn native(&self) -> Option<&'a crate::args::NativeArgs> {
        self.frame
    }

    /// Runs `f` with the frame, or with an empty frame when there is none.
    pub(crate) fn with_native<R>(&self, f: impl FnOnce(&crate::args::NativeArgs) -> R) -> R {
        match self.frame {
            Some(frame) => f(frame),
            None => f(&crate::args::NativeArgs::empty()),
        }
    }

    /// The frame as compiled code expects it: null for no arguments.
    pub(crate) fn frame(&self) -> *const c_void {
        self.frame.map_or(core::ptr::null(), |frame| frame.as_ptr())
    }
}

impl Keywords {
    /// # Safety
    ///
    /// `values` is null or points to as many keywords as the binding declares,
    /// live for as long as the Keywords is used.
    pub(crate) unsafe fn from_raw(values: *const Keyword) -> Self {
        Self { values }
    }
}
