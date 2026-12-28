use super::*;
use crate::env::{caller_or_self, refinements, EnvRef};
use crate::errors::{raise, Part};
use crate::gc::GcLock;

impl ModuleRef {
    fn definitions(self, _lock: &GcLock) -> Option<Gc<ArrayObject>> {
        unsafe { (*self.data()).refinements }
    }

    pub(super) fn refinement_owner(self) -> Option<Self> {
        // Set once before publishing the refinement.
        unsafe { (*self.data()).refinement_owner }
    }

    pub(crate) fn refined_target(self) -> Option<Self> {
        // Refinements cannot include or prepend, so the direct link to
        // the target also supplies inherited methods for alias and super.
        self.refinement_owner()?;
        self.next_ancestor()
    }
}

fn entries(list: Gc<ArrayObject>) -> impl DoubleEndedIterator<Item = ModuleRef> {
    (0..list.len()).filter_map(move |index| list.get(index).and_then(ModuleRef::from_value))
}

// A refine body appends its live sibling list to the surrounding
// activations. Ordinary using calls append individual refinement modules.
fn find_active<T>(list: Gc<ArrayObject>, mut visit: impl FnMut(ModuleRef) -> Option<T>) -> Option<T> {
    (0..list.len()).rev().find_map(|index| {
        let value = list.get(index)?;
        if let Some(module) = ModuleRef::from_value(value) {
            visit(module)
        } else {
            entries(Gc::<ArrayObject>::from_value(value)?).rev().find_map(&mut visit)
        }
    })
}

fn define(env: EnvRef, owner: ModuleRef, target: ModuleRef) -> RubyResult<(ModuleRef, Gc<ArrayObject>)> {
    let class = crate::top_level_constant(env, c"Refinement")?;
    let lock = GcLock::new();
    let list = match owner.definitions(&lock) {
        Some(list) => list,
        None => {
            let (list, _) = Gc::<ArrayObject>::create(1)?;
            unsafe { (*owner.data()).refinements = Some(list) };
            list
        }
    };
    if let Some(existing) = entries(list).find(|r| r.refined_target() == Some(target)) {
        return Ok((existing, list));
    }
    let refinement = ModuleRef::expect(create_module(class.to_bits() as *mut c_void, crate::object::MODULE)?);
    unsafe { (*refinement.data()).refinement_owner = Some(owner) };
    set_chain_super(refinement.as_void(), target.as_void());
    list.push(refinement.value());
    Ok((refinement, list))
}

crate::rust_method::rust_method!(nat_rust_module_refine, |env, receiver, args, _, block| {
    let Some(body) = block.cell() else {
        return raise(env, c"ArgumentError", &[Part::Text(b"no block given")]);
    };
    let Some(target) = ModuleRef::from_value(args.get(0)) else {
        return raise(
            env,
            c"TypeError",
            &[Part::Text(b"wrong argument type "), Part::ClassOf(args.get(0)), Part::Text(b" (expected Class or Module)")],
        );
    };
    let (refinement, siblings) = define(env, ModuleRef::expect(receiver), target)?;
    // Refined methods can call siblings added by later refine blocks.
    let active = if let Some(outer) = refinements(crate::block::block_env(body)) {
        let active = outer.copy()?;
        active.push(siblings.value());
        if crate::object::value_is_frozen(outer.value()) {
            crate::object::freeze_object(active.value());
        }
        active
    } else {
        siblings
    };
    with_module_eval_scope(refinement.value(), || {
        module_outcome(|payload| {
            crate::block::run_block(body, env, &crate::args::NativeArgs::empty(), None, refinement.value(), Some(active), payload)
        })
    })?;
    Ok(refinement.value())
});

fn activate(env: EnvRef, receiver: Value, provider: Value, main: bool) -> RubyResult<Value> {
    let caller = caller_or_self(env);
    if crate::env::in_refined_scope(caller) {
        let message: &[u8] = if main {
            b"main.using is not permitted in a proc with refinements"
        } else {
            b"Module#using is not permitted in a proc with refinements"
        };
        return raise(env, c"RuntimeError", &[Part::Text(message)]);
    }
    if crate::env::nat_rust_env_current_method(Some(caller)).is_some() || (main && crate::env::env_lexical_scope(caller).is_some()) {
        let message: &[u8] = if main { b"main.using is permitted only at toplevel" } else { b"Module#using is not permitted in methods" };
        return raise(env, c"RuntimeError", &[Part::Text(message)]);
    }
    let active = with_providers(env, refinements(caller), [provider])?;
    if active.len() > 0 {
        crate::env::activate_refinements(caller, active);
    }
    Ok(receiver)
}

pub(crate) fn with_providers(
    env: EnvRef,
    base: Option<Gc<ArrayObject>>,
    providers: impl IntoIterator<Item = Value>,
) -> RubyResult<Gc<ArrayObject>> {
    let lock = GcLock::new();
    let active = copy_list(base)?;
    for provider in providers {
        if crate::object::type_of(provider) != crate::object::MODULE {
            return raise(env, c"TypeError", &[Part::Text(b"expected Module")]);
        }
        for owner in ancestor_owners(ModuleRef::expect(provider)).into_iter().rev() {
            if let Some(list) = owner.definitions(&lock) {
                for refinement in entries(list) {
                    if find_active(active, |item| (item == refinement).then_some(())).is_none() {
                        active.push(refinement.value());
                    }
                }
            }
        }
    }
    Ok(active)
}

fn copy_list(list: Option<Gc<ArrayObject>>) -> RubyResult<Gc<ArrayObject>> {
    match list {
        Some(list) => list.copy(),
        None => Ok(Gc::<ArrayObject>::create(0)?.0),
    }
}

crate::rust_method::rust_method!(nat_rust_module_using, |env, receiver, args, _, _| activate(env, receiver, args.get(0), false));
crate::rust_method::rust_method!(nat_rust_main_using, |env, receiver, args, _, _| activate(env, receiver, args.get(0), true));
crate::rust_method::rust_method!(nat_rust_module_refinements, |_, receiver, _, _, _| {
    Ok(copy_list(ModuleRef::expect(receiver).definitions(&GcLock::new()))?.value())
});
fn used(env: EnvRef, owners: bool) -> RubyResult<Value> {
    let (list, result) = Gc::<ArrayObject>::create(0)?;
    if let Some(active) = refinements(caller_or_self(env)) {
        find_active(active, |refinement| {
            if owners {
                if let Some(owner) = refinement.refinement_owner() {
                    if !entries(list).any(|item| item == owner) {
                        list.push(owner.value());
                    }
                }
            } else {
                list.push(refinement.value());
            }
            None::<()>
        });
    }
    Ok(result)
}

crate::rust_method::rust_method!(nat_rust_used_refinements, |env, _, _, _, _| used(env, false));
crate::rust_method::rust_method!(nat_rust_used_modules, |env, _, _, _, _| used(env, true));
crate::rust_method::rust_method!(nat_rust_refinement_target, |_, receiver, _, _, _| {
    Ok(ModuleRef::expect(receiver).refined_target().map_or(Value::NIL, ModuleRef::value))
});

#[inline]
pub(crate) fn lookup(env: EnvRef, scope: *mut c_void, name: crate::symbol_object::SymbolRef) -> Option<TableMethod> {
    let Some(active) = refinements(env) else {
        return crate::thread_object::find_dispatch_method(scope, name);
    };
    lookup_active(active, scope, name)
}

fn lookup_active(active: Gc<ArrayObject>, scope: *mut c_void, name: crate::symbol_object::SymbolRef) -> Option<TableMethod> {
    // The ordinary dispatch and ancestor caches have no lexical key.
    let lock = GcLock::new();
    let mut node = Some(ModuleRef::expect_ptr(scope));
    while let Some(current) = node {
        let owner = current.constant_owner();
        if let Some(entry) =
            find_active(
                active,
                |refinement| {
                    if refinement.refined_target() == Some(owner) {
                        refinement.method_entry(&lock, name)
                    } else {
                        None
                    }
                },
            )
        {
            return Some(entry);
        }
        if !current.is_origin_hollow() {
            if let Some(entry) = current.method_entry(&lock, name) {
                return Some(entry);
            }
        }
        node = current.next_ancestor();
    }
    None
}

crate::rust_method::rust_method!(nat_rust_import_methods, |env, receiver, args, _, _| {
    for index in 0..args.len() {
        nat_rust_validate_mixin_argument(env, args.get(index))?;
    }
    let owner = ModuleRef::expect(receiver);
    let caller = caller_or_self(env);
    for index in 0..args.len() {
        let source = ModuleRef::expect(args.get(index));
        if source.next_ancestor().is_some() {
            crate::errors::warn(
                env,
                &[Part::Display(source.value()), Part::Text(b" has ancestors, but Refinement#import_methods doesn't import their methods")],
            )?;
        }
        let lock = GcLock::new();
        let names: Vec<_> =
            source.with_methods(&lock, |table| table.into_iter().flat_map(|table| table.entries().map(|entry| entry.name)).collect());
        for name in names {
            let symbol = crate::symbol_object::SymbolRef::expect_ptr(name);
            let Some(TableMethod { method: Some(method), visibility }) = source.method_entry(&lock, symbol) else { continue };
            let Some(copy) = crate::method::import_method(owner, symbol, method, caller) else {
                return raise(
                    env,
                    c"ArgumentError",
                    &[
                        Part::Text(b"Can't import method which is not defined with Ruby code: "),
                        Part::Display(source.value()),
                        Part::Text(b"#"),
                        Part::Display(symbol.value()),
                    ],
                );
            };
            insert_method_body(receiver, name, copy, visibility);
        }
    }
    Ok(receiver)
});
