use crate::{env::EnvRef, gc::GcCell, Value};
use alloc::{
    collections::{BTreeMap, VecDeque},
    vec::Vec,
};
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

// Keys are weak. After marking, an unreachable key is only an object_id,
// never a pointer to dereference (sweeping may already have reused it).
struct Registry {
    live: BTreeMap<u64, Vec<Value>>,
    pending: VecDeque<(u64, Value)>,
}

static REGISTRY: GcCell<Registry> = GcCell::new(Registry { live: BTreeMap::new(), pending: VecDeque::new() });
static PENDING: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

pub(crate) fn visit(mut mark: impl FnMut(Value)) {
    REGISTRY.with_ref(|registry| {
        for callback in registry.live.values().flatten() {
            mark(*callback);
        }
        for (_, callback) in &registry.pending {
            mark(*callback);
        }
    });
}

pub(crate) fn enqueue(mut marked: impl FnMut(Value) -> bool) {
    REGISTRY.with(|registry| {
        registry.live.retain(|id, callbacks| {
            if marked(Value::from_bits(*id)) {
                return true;
            }
            registry.pending.extend(callbacks.drain(..).map(|callback| (*id, callback)));
            false
        });
        PENDING.store(!registry.pending.is_empty(), Relaxed);
    });
}

pub(crate) fn copy(source: Value, target: Value) {
    REGISTRY.with(|registry| {
        if let Some(callbacks) = registry.live.get(&source.to_bits()).cloned() {
            registry.live.insert(target.to_bits(), callbacks);
        }
    });
}

pub(crate) fn clear() {
    REGISTRY.with(|registry| {
        registry.live.clear();
        registry.pending.clear();
        PENDING.store(false, Relaxed);
    });
}

pub(crate) fn checkpoint(env: EnvRef) {
    if PENDING.load(Relaxed) && !RUNNING.load(Relaxed) && crate::thread_object::can_run_finalizers() {
        drain(env, false);
    }
}

pub(crate) fn drain(env: EnvRef, exiting: bool) {
    if RUNNING.swap(true, Relaxed) {
        return;
    }
    loop {
        let next = REGISTRY.with(|registry| {
            if exiting && registry.pending.is_empty() {
                if let Some((id, callbacks)) = registry.live.pop_first() {
                    registry.pending.extend(callbacks.into_iter().map(|callback| (id, callback)));
                }
            }
            let next = registry.pending.pop_front();
            PENDING.store(!registry.pending.is_empty(), Relaxed);
            next
        });
        let Some((id, callback)) = next else { break };
        if let Ok(space) = crate::top_level_constant(env, c"ObjectSpace") {
            let _ = crate::send_with_arguments(env, space, c"run_finalizer", &[callback, Value::from_fixnum(id as i64)]);
        }
    }
    RUNNING.store(false, Relaxed);
}

crate::rust_call::rust_call!(nat_rust_finalizable, |_, _, args| Ok(Value::from_bool(crate::object::value_has_instance_variables(
    args.get(0)
))));

crate::rust_call::rust_call!(nat_rust_finalizer_captures_self, |_, _, args| {
    let callback = args.get(1);
    Ok(Value::from_bool(
        crate::object::type_of(callback) == crate::object::PROC
            && crate::proc_object::proc_block(callback)
                .is_some_and(|block| crate::block::block_receiver(block).to_bits() == args.get(0).to_bits()),
    ))
});

crate::rust_call::rust_call!(nat_rust_define_finalizer, |env, _, args| {
    let object = args.get(0);
    let callback = args.get(1);
    let mut index = 0;
    loop {
        crate::assert_not_frozen(env, object)?;
        // Equality can run Ruby and reenter this registry. Append atomically
        // with the end check, but never hold the registry across Ruby code.
        let previous = REGISTRY.with(|registry| {
            let list = registry.live.entry(object.to_bits()).or_default();
            let previous = list.get(index).copied();
            if previous.is_none() {
                list.push(callback);
            }
            previous
        });
        let Some(previous) = previous else { return Ok(callback) };
        if previous.to_bits() == callback.to_bits() || crate::send_with_arguments(env, previous, c"==", &[callback])?.is_truthy() {
            return Ok(previous);
        }
        index += 1;
    }
});

crate::rust_call::rust_call!(nat_rust_undefine_finalizer, |env, _, args| {
    let object = args.get(0);
    crate::assert_not_frozen(env, object)?;
    REGISTRY.with(|registry| {
        registry.live.remove(&object.to_bits());
    });
    Ok(object)
});
