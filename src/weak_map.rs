use alloc::collections::BTreeMap;

use crate::{array_object::ArrayObject, gc::GcCell, object::Gc, Block, RubyResult, Value};

#[derive(Default)]
struct WeakMap {
    indices: BTreeMap<u64, usize>,
    entries: BTreeMap<usize, (Value, Value)>,
    next_order: usize,
}

// Neither the owning maps nor their keys and values are GC roots. The
// collector removes dead entries before their addresses can be reused.
static MAPS: GcCell<BTreeMap<u64, WeakMap>> = GcCell::new(BTreeMap::new());

fn immediate(value: Value) -> bool {
    value.is_nil() || value.is_boolean() || value.as_fixnum().is_some()
}

pub(crate) fn retain_live(mut marked: impl FnMut(Value) -> bool) {
    MAPS.with(|maps| {
        maps.retain(|owner, map| {
            if !marked(Value::from_bits(*owner)) {
                return false;
            }
            let mut live = |value| immediate(value) || marked(value);
            map.entries.retain(|_, (key, value)| {
                let keep = live(*key) && live(*value);
                if !keep {
                    map.indices.remove(&key.to_bits());
                }
                keep
            });
            true
        });
    });
}

fn get(map: Value, key: Value) -> Option<Value> {
    MAPS.with_ref(|maps| {
        let map = maps.get(&map.to_bits())?;
        let index = map.indices.get(&key.to_bits())?;
        Some(map.entries.get(index)?.1)
    })
}

fn insert(map: Value, key: Value, value: Value) {
    MAPS.with(|maps| {
        let map = maps.entry(map.to_bits()).or_default();
        let index = map.indices.entry(key.to_bits()).or_insert_with(|| {
            let order = map.next_order;
            map.next_order = order.wrapping_add(1);
            order
        });
        map.entries.insert(*index, (key, value));
    });
}

fn visit(map: Value, mut visit_entry: impl FnMut(Value, Value) -> RubyResult<()>) -> RubyResult<()> {
    // Fetch one live pair at a time. A callback may collect, remove or
    // append entries before the next iteration.
    let mut next = 0;
    loop {
        let entry = MAPS.with_ref(|maps| {
            let map = maps.get(&map.to_bits())?;
            let (index, pair) = map.entries.range(next..).next()?;
            Some((*index, *pair))
        });
        let Some((index, (key, value))) = entry else { return Ok(()) };
        next = index.wrapping_add(1);
        visit_entry(key, value)?;
    }
}

fn members(map: Value, keys: bool) -> RubyResult<Value> {
    let (array, result) = Gc::<ArrayObject>::create(0)?;
    visit(map, |key, value| {
        array.push(if keys { key } else { value });
        Ok(())
    })?;
    Ok(result)
}

fn each(map: Value, block: &Block, keys: bool, values: bool) -> RubyResult<Value> {
    visit(map, |key, value| {
        match (keys, values) {
            (true, true) => block.run(&[key, value]),
            (true, false) => block.run(&[key]),
            _ => block.run(&[value]),
        }
        .map(|_| ())
    })?;
    Ok(map)
}

fn inspect_member(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    if immediate(value) || crate::object::type_of(value) == crate::object::SYMBOL {
        crate::send_with_arguments(env, value, c"inspect", &[])
    } else {
        crate::kernel_module::default_inspect(env, value)
    }
}

fn inspect(env: crate::env::EnvRef, map: Value) -> RubyResult<Value> {
    let class = crate::module_object::nat_rust_module_inspect_string(crate::object::real_class(map))?;
    let text = crate::format_start(c"#<")?;
    crate::append_parts(text, b"", class, b":")?;
    crate::append_parts(text, b"", crate::kernel_module::hex_text(map.to_bits())?, b"")?;
    let mut separator: &[u8] = b": ";
    visit(map, |key, value| {
        crate::append_parts(text, separator, inspect_member(env, key)?, b" => ")?;
        crate::append_parts(text, b"", inspect_member(env, value)?, b"")?;
        separator = b", ";
        Ok(())
    })?;
    crate::append_parts(text, b">", Value::NIL, b"")?;
    Ok(text)
}

crate::rust_method::rust_method!(nat_rust_weak_map_get, |_, map, args, _, _| Ok(get(map, args.get(0)).unwrap_or(Value::NIL)));
crate::rust_method::rust_method!(nat_rust_weak_map_set, |_, map, args, _, _| {
    let value = args.get(1);
    insert(map, args.get(0), value);
    Ok(value)
});
crate::rust_method::rust_method!(nat_rust_weak_map_has_key, |_, map, args, _, _| Ok(Value::from_bool(get(map, args.get(0)).is_some())));
crate::rust_method::rust_method!(nat_rust_weak_map_delete, |_, map, args, _, block| {
    let key = args.get(0);
    let entry = MAPS.with(|maps| {
        let map = maps.get_mut(&map.to_bits())?;
        let index = map.indices.remove(&key.to_bits())?;
        map.entries.remove(&index)
    });
    match entry {
        Some((_, value)) => Ok(value),
        None if block.is_null() => Ok(Value::NIL),
        None => block.run(&[key]),
    }
});
crate::rust_method::rust_method!(nat_rust_weak_map_size, |_, map, _, _, _| Ok(Value::from_nonnegative_fixnum(
    MAPS.with_ref(|maps| { maps.get(&map.to_bits()).map_or(0, |map| map.entries.len()) })
)));
crate::rust_method::rust_method!(nat_rust_weak_map_keys, |_, map, _, _, _| members(map, true));
crate::rust_method::rust_method!(nat_rust_weak_map_values, |_, map, _, _, _| members(map, false));
crate::rust_method::rust_method!(nat_rust_weak_map_each, |_, map, _, _, block| each(map, &block, true, true));
crate::rust_method::rust_method!(nat_rust_weak_map_each_key, |_, map, _, _, block| each(map, &block, true, false));
crate::rust_method::rust_method!(nat_rust_weak_map_each_value, |_, map, _, _, block| each(map, &block, false, true));
crate::rust_method::rust_method!(nat_rust_weak_map_inspect, |env, map, _, _, _| inspect(env, map));
