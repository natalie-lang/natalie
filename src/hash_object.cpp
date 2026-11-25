#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <cstring>

namespace Natalie {

extern "C" void nat_rust_hash_table_init(void *) noexcept;
extern "C" void nat_rust_hash_table_drop(void *) noexcept;
extern "C" void nat_rust_hash_table_clear(void *) noexcept;
extern "C" size_t nat_rust_hash_table_len(const void *) noexcept;
extern "C" size_t nat_rust_hash_table_capacity(const void *) noexcept;
extern "C" bool nat_rust_hash_table_compares_by_identity(const void *) noexcept;
extern "C" void nat_rust_hash_table_set_identity(void *, bool) noexcept;
extern "C" bool nat_rust_hash_table_reserve(void *, size_t, size_t) noexcept;
struct HashTableHandle {
    HashObject *owner;
    void *table;
    HashKey **head;
    const size_t *iteration_depth;

    static HashTableHandle from(HashObject *hash) {
        return { hash, hash->m_table.data, &hash->m_key_list, &hash->m_iteration_depth };
    }
};
struct HashIterationHandle {
    HashObject *owner;
    HashKey *const *head;
    size_t *depth;
    size_t data_offset;

    static HashIterationHandle from(HashObject *hash) {
        auto *head = hash->m_key_list;
        return { hash, &hash->m_key_list, &hash->m_iteration_depth, head ? head->data_offset() : 0 };
    }

    static Value to_h_without_block(Env *env, HashObject *owner) {
        auto *base_class = GlobalEnv::the()->Hash();
        if (owner->klass() == base_class)
            return owner;
        auto *copy = owner->duplicate(env).as_hash();
        copy->set_klass(base_class);
        return copy;
    }
};
extern "C" Rust::Status nat_rust_hash_table_lookup(Env *, const HashTableHandle *, uint64_t, bool remove, bool *found, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_hash_table_put(Env *, const HashTableHandle *, uint64_t, uint64_t, bool only_if_absent, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_hash_clear_links(HashKey *, size_t) noexcept;

extern "C" void nat_rust_hash_key_init(void *, uint64_t, uint64_t, size_t) noexcept;
extern "C" void nat_rust_hash_key_copy(void *, const void *) noexcept;
extern "C" uint64_t nat_rust_hash_entry_key(const void *) noexcept;
extern "C" uint64_t nat_rust_hash_entry_value(const void *) noexcept;
extern "C" Rust::Status nat_rust_hash_trace_entry(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

HashKey::HashKey(Value key, Value val, size_t hash) {
    nat_rust_hash_key_init(m_data, nat_llvm_pack(key), nat_llvm_pack(val), hash);
}

HashKey::HashKey(const HashKey &other)
    : Cell { other } {
    nat_rust_hash_key_copy(m_data, other.m_data);
}

Value HashKey::key() const {
    return nat_llvm_unpack(nat_rust_hash_entry_key(m_data));
}

Value HashKey::val() const {
    return nat_llvm_unpack(nat_rust_hash_entry_value(m_data));
}

void HashKey::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_hash_trace_entry(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" Rust::Status nat_rust_hash_key_eql(Env *env, uint64_t key, uint64_t entry_key, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        Rust::CheckedExit exit;
        auto result = nat_llvm_unpack(key).send(env, "eql?"_s, Args { nat_llvm_unpack(entry_key) }, nullptr, &exit);
        *payload = exit.status == Rust::Status::Ok ? result.is_truthy() : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

HashObject::Table::Table() {
    nat_rust_hash_table_init(data);
}

HashObject::Table::~Table() {
    nat_rust_hash_table_drop(data);
}

size_t HashObject::size() const {
    return nat_rust_hash_table_len(m_table.data);
}

bool HashObject::is_large() {
    return nat_rust_hash_table_capacity(m_table.data) >= 100;
}

bool HashObject::is_ruby2_keywords_hash(Env *env, Value hash) {
    return hash.as_hash_or_raise(env)->m_is_ruby2_keywords_hash;
}

Value HashObject::ruby2_keywords_hash(Env *env, Value hash) {
    auto result = hash.as_hash_or_raise(env)->duplicate(env).as_hash();
    result->m_is_ruby2_keywords_hash = true;
    return result;
}

Value HashObject::compare_by_identity(Env *env) {
    assert_not_frozen(env);
    if (is_comparing_by_identity())
        return this;
    if (m_iteration_depth)
        env->raise("RuntimeError", "compare_by_identity during iteration");
    return rebuild(env, true);
}

bool HashObject::is_comparing_by_identity() const {
    return nat_rust_hash_table_compares_by_identity(m_table.data);
}

void HashObject::set_comparing_by_identity(bool enabled) {
    nat_rust_hash_table_set_identity(m_table.data, enabled);
}

Optional<Value> HashObject::key_lookup(Env *env, Value key, bool remove) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto handle = HashTableHandle::from(this);
    bool found;
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_table_lookup(env, &handle, nat_llvm_pack(key), remove, &found, &native_exception, &payload);
    auto value = nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
    if (found)
        return value;
    return {};
}

Optional<Value> HashObject::get(Env *env, Value key) {
    return key_lookup(env, key, false);
}

extern "C" size_t nat_rust_hash_key_data_offset(const HashKey *entry) noexcept {
    return entry->data_offset();
}

extern "C" bool nat_rust_hash_key_is_numeric(uint64_t bits) noexcept {
    auto key = nat_llvm_unpack(bits);
    return key.is_float() || key.is_integer();
}

extern "C" Rust::Status nat_rust_hash_call_key_hash(Env *env, uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto key = nat_llvm_unpack(bits);
        return static_cast<uint64_t>(key.send(env, "hash"_s).integer().to_nat_int_t());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_allocate_entry(uint64_t key, uint64_t value, size_t hash, HashKey **entry, size_t *data_offset, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        *entry = HashKey::create(nat_llvm_unpack(key), nat_llvm_unpack(value), hash);
        *data_offset = (*entry)->data_offset();
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_insert_error(Env *env, bool out_of_memory, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        if (out_of_memory)
            throw std::bad_alloc {};
        env->raise("RuntimeError", "can't add a new key into hash during iteration");
    },
        native_exception, payload);
}

extern "C" void nat_rust_hash_set_default(void *, uint64_t) noexcept;
extern "C" void nat_rust_hash_copy_default(void *, const void *) noexcept;
extern "C" void nat_rust_hash_set_default_proc(void *, uint64_t) noexcept;
extern "C" uint64_t nat_rust_hash_default_proc(const void *) noexcept;
extern "C" uint64_t nat_rust_hash_default_value(const void *) noexcept;
extern "C" Rust::Status nat_rust_hash_trace_default(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_hash_get_default(Env *, HashObject *, const void *defaults, const uint64_t *key, std::exception_ptr *, uint64_t *) noexcept;

HashObject::HashObject(ClassObject *klass)
    : Object { Object::Type::Hash, klass } {
    nat_rust_hash_set_default(m_default, NIL_VALUE);
}

extern "C" Rust::Status nat_rust_hash_copy_entries(Env *, const HashIterationHandle *, const HashTableHandle *, bool omit_nil, std::exception_ptr *, uint64_t *) noexcept;

void HashObject::copy_entries(Env *env, const HashObject &other, bool omit_nil) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto source = HashIterationHandle::from(const_cast<HashObject *>(&other));
    auto destination = HashTableHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_copy_entries(env, &source, &destination, omit_nil, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

HashObject::HashObject(Env *env, const HashObject &other)
    : Object { other } {
    set_comparing_by_identity(other.is_comparing_by_identity());
    nat_rust_hash_copy_default(m_default, other.m_default);
    copy_entries(env, other);
}

extern "C" Rust::Status nat_rust_hash_call_default_proc(Env *env, HashObject *hash, uint64_t proc, uint64_t key, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        return nat_llvm_unpack(proc).as_proc()->call_checked(env, { hash, nat_llvm_unpack(key) }, nullptr, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status HashObject::get_default_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto key = args.maybe_at(0);
        uint64_t argument = key ? nat_llvm_pack(key.value()) : 0;
        auto *hash = self.as_hash();
        return nat_rust_hash_get_default(env, hash, hash->m_default, key ? &argument : nullptr, native_exception, payload);
    },
        native_exception, payload);
}

Value HashObject::set_default(Env *env, Value value) {
    assert_not_frozen(env);
    nat_rust_hash_set_default(m_default, nat_llvm_pack(value));
    return value;
}

Value HashObject::default_value() {
    return nat_llvm_unpack(nat_rust_hash_default_value(m_default));
}

bool HashObject::store_entry(Env *env, Value key, Value value, bool only_if_absent) {
    NAT_GC_GUARD_VALUE(key);
    NAT_GC_GUARD_VALUE(value);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    assert_not_frozen(env);
    if (!only_if_absent && !is_comparing_by_identity() && key.is_string() && !key->is_frozen())
        key = key.as_string()->duplicate(env);

    auto handle = HashTableHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_table_put(env, &handle, nat_llvm_pack(key), nat_llvm_pack(value), only_if_absent, &native_exception, &payload);
    return Rust::unwrap(status, payload, native_exception) != 0;
}

void HashObject::put(Env *env, Value key, Value value) {
    store_entry(env, key, value, false);
}

bool HashObject::put_if_absent(Env *env, Value key, Value value) {
    return store_entry(env, key, value, true);
}

Optional<Value> HashObject::remove(Env *env, Value key) {
    return key_lookup(env, key, true);
}

Value HashObject::clear(Env *env) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    assert_not_frozen(env);
    if (m_key_list)
        nat_rust_hash_clear_links(m_key_list, m_key_list->data_offset());
    nat_rust_hash_table_clear(m_table.data);
    m_key_list = nullptr;
    return this;
}

Value HashObject::default_proc(Env *env) {
    return nat_llvm_unpack(nat_rust_hash_default_proc(m_default));
}

void HashObject::set_default_proc(ProcObject *proc) {
    nat_rust_hash_set_default_proc(m_default, proc ? nat_llvm_pack(proc) : NIL_VALUE);
}

Value HashObject::set_default_proc(Env *env, Value value) {
    assert_not_frozen(env);
    if (value == Value::nil()) {
        set_default_proc(nullptr);
        return value;
    }
    auto to_proc = "to_proc"_s;
    auto to_proc_value = value;
    if (value.respond_to(env, to_proc))
        to_proc_value = value.send(env, to_proc);
    to_proc_value.assert_type(env, Type::Proc, "Proc");
    auto proc = to_proc_value.as_proc();
    auto arity = proc->arity();
    if (proc->is_lambda() && arity != 2)
        env->raise("TypeError", "default_proc takes two arguments (2 for {})", (long long)arity);
    set_default_proc(proc);
    return value;
}

extern "C" HashKey *nat_rust_hash_next_key(HashKey *head, HashKey *node, size_t data_offset) noexcept;

extern "C" HashKey *nat_rust_hash_live_entry(HashKey *const volatile *cursor) noexcept {
    return *cursor;
}

HashObject::iterator HashObject::iterator::operator++() {
    m_key = nat_rust_hash_next_key(m_hash->m_key_list, m_key, m_key->data_offset());
    return *this;
}

Value HashObject::initialize(Env *env, Optional<Value> default_arg, Optional<Value> capacity, Block *block) {
    assert_not_frozen(env);

    if (capacity) {
        const auto capacity_int = IntegerMethods::convert_to_native_type<ssize_t>(env, capacity.value());
        if (capacity_int > 0) {
            std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
            auto offset = m_key_list ? m_key_list->data_offset() : 0;
            if (!nat_rust_hash_table_reserve(m_table.data, static_cast<size_t>(capacity_int), offset))
                throw std::bad_alloc {};
        }
    }

    if (block) {
        if (default_arg) {
            env->raise("ArgumentError", "wrong number of arguments (given 1, expected 0)");
        }
        set_default_proc(ProcObject::create(block));
    } else {
        set_default(env, default_arg.value_or(Value::nil()));
    }
    return this;
}

extern "C" Rust::Status nat_rust_hash_construct_pairs(Env *, HashObject *, const uint64_t *rows, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_hash_construct_args(Env *, HashObject *, const Args *, size_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_hash_construct_words(Env *, HashObject *, const void *, size_t, std::exception_ptr *, uint64_t *) noexcept;

static void construct_hash_entries(Env *env, HashObject *hash, const void *values, size_t count) {
    assert(count % 2 == 0);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_construct_words(env, hash, values, count, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

HashObject::HashObject(Env *env, std::initializer_list<Value> items)
    : HashObject { env, items.size(), items.begin() } { }

HashObject::HashObject(Env *env, size_t count, const Value *items)
    : HashObject {} {
    construct_hash_entries(env, this, items, count);
}

HashObject *HashObject::create_from_words(Env *env, size_t count, const uint64_t *items) {
    auto *hash = HashObject::create();
    construct_hash_entries(env, hash, items, count);
    return hash;
}

extern "C" Rust::Status nat_rust_hash_invalid_pair_type(Env *env, uint64_t bits, size_t index, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto pair = nat_llvm_unpack(bits);
        auto klass = pair.is_nil() || pair.is_true() || pair.is_false() ? pair.inspected(env) : pair.klass()->inspected(env);
        env->raise("ArgumentError", "wrong element type {} at {} (expected array)", klass, index);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_invalid_pair_size(Env *env, size_t size, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ArgumentError", "invalid number of elements ({} for 1..2)", size);
    },
        native_exception, payload);
}

// Hash[]
Value HashObject::square_new(Env *env, ClassObject *klass, Args &&args) {
    if (args.size() == 1) {
        Value value = args[0];
        if (!value.is_hash() && value.respond_to(env, "to_hash"_s))
            value = value.to_hash(env);
        if (value.is_hash()) {
            auto hash = HashObject::create(env, *value.as_hash());
            nat_rust_hash_set_default(hash->m_default, NIL_VALUE);
            if (hash->is_comparing_by_identity())
                hash->rebuild(env, false);
            hash->set_klass(klass);
            return hash;
        }

        if (!value.is_array() && value.respond_to(env, "to_ary"_s))
            value = value.to_ary(env);
        if (value.is_array()) {
            auto *hash = HashObject::create(klass);
            // Keep the coerced Array on the native stack across key callbacks.
            auto rows = nat_llvm_pack(value);
            std::exception_ptr native_exception;
            uint64_t payload;
            auto status = nat_rust_hash_construct_pairs(env, hash, &rows, &native_exception, &payload);
            Rust::unwrap(status, payload, native_exception);
            return hash;
        }
    }
    if (args.size() % 2 != 0)
        env->raise("ArgumentError", "odd number of arguments for Hash");
    auto *hash = HashObject::create(klass);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_construct_args(env, hash, &args, args.size(), &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return hash;
}

extern "C" Rust::Status nat_rust_hash_inspect(Env *, const HashIterationHandle *, const RecursionFrame **, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_hash_render_inspection(Env *env, uint64_t bits, bool key, bool *label, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto item = nat_llvm_unpack(bits);
        *label = key && item.is_symbol();
        if (*label) {
            auto symbol = item.as_symbol();
            if (symbol->is_invalid_name())
                return nat_llvm_pack(symbol->inspect(env)->delete_prefix(env, StringObject::create(":")));
            return nat_llvm_pack(symbol->to_s(env));
        }

        auto rendered = item.send(env, "inspect"_s);
        if (rendered.is_string())
            return nat_llvm_pack(rendered);
        if (rendered.respond_to(env, "to_s"_s))
            rendered = rendered.send(env, "to_s"_s);
        else
            rendered = StringObject::create("?");
        if (!rendered.is_string())
            rendered = StringObject::format("#<{}:{}>", rendered.klass()->inspect_module(), String::hex(Object::object_id(rendered), String::HexFormat::LowercaseAndPrefixed));
        return nat_llvm_pack(rendered);
    },
        native_exception, payload);
}

Value HashObject::inspect(Env *env) {
    auto handle = HashIterationHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_inspect(env, &handle, FiberObject::current()->recursion_slot(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

String HashObject::dbg_inspect(int indent) const {
    auto str = String::format("<HashObject {h} size={} {", this, size());
    size_t index = 0;
    for (auto pair : *this) {
        str.append_char('\n');
        str.append_char(' ', indent + 2);
        str.append(pair.key().dbg_inspect(indent + 2));
        str.append(" => ");
        str.append(pair.val().dbg_inspect(indent + 2));
        if (index < size() - 1)
            str.append_char(',');
        index++;
    }
    str.append("}>");
    return str;
}

extern "C" Rust::Status nat_rust_hash_ref(Env *, HashObject *, uint64_t key, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_hash_send_default(Env *env, HashObject *hash, uint64_t key, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        Rust::CheckedExit exit;
        auto value = hash->send(env, "default"_s, Args { nat_llvm_unpack(key) }, nullptr, MethodVisibility::Private, {}, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(value) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

Value HashObject::ref(Env *env, Value key) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_ref(env, this, nat_llvm_pack(key), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status HashObject::ref_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_hash_ref(env, self.as_hash(), nat_llvm_pack(args[0]), native_exception, payload);
    },
        native_exception, payload);
}

Value HashObject::refeq(Env *env, Value key, Value val) {
    put(env, key, val);
    return val;
}

extern "C" Rust::Status nat_rust_hash_rebuild(Env *, const HashIterationHandle *, const HashTableHandle *, const HashTableHandle *, std::exception_ptr *, uint64_t *) noexcept;

Value HashObject::rebuild(Env *env, bool compare_by_identity) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *scratch = HashObject::create();
    scratch->set_comparing_by_identity(compare_by_identity);
    auto source = HashIterationHandle::from(this);
    auto receiver = HashTableHandle::from(this);
    auto staged = HashTableHandle::from(scratch);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_rebuild(env, &source, &receiver, &staged, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return this;
}

Value HashObject::rehash(Env *env) {
    assert_not_frozen(env);
    if (m_iteration_depth)
        env->raise("RuntimeError", "rehash during iteration");
    return rebuild(env, is_comparing_by_identity());
}

Value HashObject::replace(Env *env, Value other) {
    assert_not_frozen(env);

    auto other_hash = other.to_hash(env);
    if (this == other_hash)
        return this;

    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    clear(env);
    set_comparing_by_identity(other_hash->is_comparing_by_identity());
    copy_entries(env, *other_hash);
    nat_rust_hash_copy_default(m_default, other_hash->m_default);
    return this;
}

Value HashObject::delete_key(Env *env, Value key, Block *block) {
    assert_not_frozen(env);
    auto val = remove(env, key);
    if (val)
        return val.value();
    else if (block)
        return block->run(env, {}, nullptr);
    else
        return Value::nil();
}

Value HashObject::size(Env *env) const {
    return IntegerMethods::from_size_t(env, size());
}

extern "C" Rust::Status nat_rust_hash_compare_equal(Env *, const HashIterationHandle *, HashObject *, const RecursionFrame **, bool strict, std::exception_ptr *, uint64_t *) noexcept;

bool HashObject::compare_equal(Env *env, Value other, bool strict) {
    if (!other.is_hash() || size() != other.as_hash()->size())
        return false;

    auto handle = HashIterationHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_compare_equal(env, &handle, other.as_hash(), FiberObject::current()->recursion_slot(), strict, &native_exception, &payload);
    return Rust::unwrap(status, payload, native_exception) != 0;
}

bool HashObject::eq(Env *env, Value other) {
    return compare_equal(env, other, false);
}

bool HashObject::eql(Env *env, Value other) {
    return compare_equal(env, other, true);
}

extern "C" Rust::Status nat_rust_hash_is_subset(Env *, const HashIterationHandle *, HashObject *, size_t, size_t, bool strict, std::exception_ptr *, uint64_t *) noexcept;

bool HashObject::compare_subset(Env *env, Value other, bool reverse, bool strict) {
    auto *operand = other.to_hash(env);
    auto *subset = reverse ? operand : this;
    auto *superset = reverse ? this : operand;
    auto handle = HashIterationHandle::from(subset);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_is_subset(env, &handle, superset, subset->size(), superset->size(), strict, &native_exception, &payload);
    return Rust::unwrap(status, payload, native_exception) != 0;
}

bool HashObject::gte(Env *env, Value other) {
    return compare_subset(env, other, true, false);
}

bool HashObject::gt(Env *env, Value other) {
    return compare_subset(env, other, true, true);
}

bool HashObject::lte(Env *env, Value other) {
    return compare_subset(env, other, false, false);
}

bool HashObject::lt(Env *env, Value other) {
    return compare_subset(env, other, false, true);
}

enum class HashTraversal : uint8_t {
    Each,
    DeleteIf,
    KeepIf,
};

extern "C" Rust::Status nat_rust_hash_iterate(Env *, Block *, const HashIterationHandle *, HashTraversal, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_hash_enumerator(Env *env, HashObject *hash, const char *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *size_block = Block::create(*env, hash, HashObject::size_fn, 0);
        Rust::CheckedExit exit;
        auto result = Value { hash }.send(env, "enum_for"_s, Args { SymbolObject::intern({ name, std::strlen(name) }) }, size_block, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_assert_mutable(Env *env, HashObject *hash, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        hash->assert_not_frozen(env);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_delete_key(Env *env, HashObject *hash, uint64_t key, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        hash->delete_key(env, nat_llvm_unpack(key), nullptr);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

static Rust::Status traverse_hash(Env *env, Value self, const Args &args, Block *block, HashTraversal traversal, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto handle = HashIterationHandle::from(self.as_hash());
        return nat_rust_hash_iterate(env, block, &handle, traversal, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status HashObject::each_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return traverse_hash(env, self, args, block, HashTraversal::Each, native_exception, payload);
}

Rust::Status HashObject::delete_if_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return traverse_hash(env, self, args, block, HashTraversal::DeleteIf, native_exception, payload);
}

Rust::Status HashObject::keep_if_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return traverse_hash(env, self, args, block, HashTraversal::KeepIf, native_exception, payload);
}

Value HashObject::delete_if(Env *env, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = delete_if_checked(env, this, {}, block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value HashObject::keep_if(Env *env, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = keep_if_checked(env, this, {}, block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value HashObject::except(Env *env, Args &&args) {
    return select_keys(env, args, true);
}

extern "C" Rust::Status nat_rust_hash_fetch(Env *, Block *, std::exception_ptr *, HashObject *, uint64_t key, const uint64_t *default_value, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_hash_fetch_values(Env *, Block *, std::exception_ptr *, HashObject *, const Args *, size_t count, uint64_t *payload) noexcept;

extern "C" Rust::Status nat_rust_hash_lookup(Env *env, HashObject *hash, uint64_t key, bool *found, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = hash->get(env, nat_llvm_unpack(key));
        *found = value.has_value();
        return nat_llvm_pack(value.value_or(Value::nil()));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_fetch_error(Env *env, HashObject *hash, uint64_t key, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise_key_error(hash, nat_llvm_unpack(key));
    },
        native_exception, payload);
}

static Rust::Status fetch_hash(Env *env, HashObject *hash, Value key, Optional<Value> default_value, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    uint64_t fallback = default_value ? nat_llvm_pack(default_value.value()) : 0;
    return nat_rust_hash_fetch(env, block, native_exception, hash, nat_llvm_pack(key), default_value ? &fallback : nullptr, payload);
}

Value HashObject::fetch(Env *env, Value key, Optional<Value> default_value, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = fetch_hash(env, this, key, default_value, block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status HashObject::fetch_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        return fetch_hash(env, self.as_hash(), args[0], args.maybe_at(1), block, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status HashObject::fetch_values_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_hash_fetch_values(env, block, native_exception, self.as_hash(), &args, args.size(), payload);
}

extern "C" Rust::Status nat_rust_hash_collect_entries(Env *, const HashIterationHandle *, ArrayObject *, bool keys, std::exception_ptr *, uint64_t *) noexcept;

Value HashObject::collect_entries(Env *env, bool keys) {
    auto *result = ArrayObject::create(size());
    auto handle = HashIterationHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_collect_entries(env, &handle, result, keys, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

Value HashObject::keys(Env *env) {
    return collect_entries(env, true);
}

extern "C" Rust::Status nat_rust_hash_to_h(Env *, Block *, HashObject *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_hash_to_h_without_block(Env *env, HashObject *source, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(HashIterationHandle::to_h_without_block(env, source)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_prepare_to_h(HashObject *source, HashIterationHandle *handle, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *destination = HashObject::create();
        *handle = HashIterationHandle::from(source);
        return nat_llvm_pack(destination);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_coerce_pair(Env *env, uint64_t pair, uint64_t *key, uint64_t *value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto result = nat_llvm_unpack(pair);
        if (!result.is_array() && result.respond_to(env, "to_ary"_s))
            result = result.to_ary(env);
        if (!result.is_array())
            env->raise("TypeError", "wrong element type {} (expected array)", result.klass()->inspect_module());
        auto array = result.as_array();
        if (array->size() != 2)
            env->raise("ArgumentError", "element has wrong array length (expected 2, was {})", array->size());
        *key = nat_llvm_pack((*array)[0]);
        *value = nat_llvm_pack((*array)[1]);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_create_hash(std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(HashObject::create());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_store_pair(Env *env, HashObject *destination, uint64_t key, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        destination->put(env, nat_llvm_unpack(key), nat_llvm_unpack(value));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

Rust::Status HashObject::to_h_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_hash_to_h(env, block, self.as_hash(), native_exception, payload);
    },
        native_exception, payload);
}

Value HashObject::values(Env *env) {
    return collect_entries(env, false);
}

extern "C" Rust::Status nat_rust_hash_digest(Env *, const HashIterationHandle *, const RecursionFrame **, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_hash_redundant_component(Env *env, HashObject *owner, uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return owner->eql(env, nat_llvm_unpack(bits)); }, native_exception, payload);
}

Value HashObject::hash(Env *env) {
    auto handle = HashIterationHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_digest(env, &handle, FiberObject::current()->recursion_slot(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool HashObject::has_key(Env *env, Value key) {
    return get(env, key).has_value();
}

extern "C" Rust::Status nat_rust_hash_has_value(Env *, const HashIterationHandle *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

bool HashObject::has_value(Env *env, Value value) {
    auto handle = HashIterationHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_has_value(env, &handle, nat_llvm_pack(value), &native_exception, &payload);
    return Rust::unwrap(status, payload, native_exception) != 0;
}

extern "C" Rust::Status nat_rust_hash_duplicate(Env *env, HashObject *hash, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(hash->duplicate(env)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_merge(Env *, Block *, HashObject *, bool in_place, const Args *, size_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_hash_merge_source(Env *env, uint64_t argument, HashIterationHandle *source, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        *source = HashIterationHandle::from(nat_llvm_unpack(argument).to_hash(env));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

Rust::Status HashObject::merge_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_hash_merge(env, block, self.as_hash(), false, &args, args.size(), native_exception, payload);
}

Rust::Status HashObject::merge_in_place_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_hash_merge(env, block, self.as_hash(), true, &args, args.size(), native_exception, payload);
}

extern "C" Rust::Status nat_rust_hash_select_keys(Env *, const HashIterationHandle *, HashObject *, const Args *, size_t, bool except, std::exception_ptr *, uint64_t *) noexcept;

Value HashObject::select_keys(Env *env, const Args &args, bool except) {
    auto *result = HashObject::create();
    result->set_comparing_by_identity(is_comparing_by_identity());
    auto handle = HashIterationHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_select_keys(env, &handle, result, &args, args.size(), except, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

Value HashObject::slice(Env *env, Args &&args) {
    return select_keys(env, args, false);
}

void HashObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    visitor.visit(m_key_list);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_trace_default(m_default, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" bool nat_rust_hash_compact_in_place(const HashTableHandle *) noexcept;

Value HashObject::compact(Env *env) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *result = HashObject::create();
    nat_rust_hash_copy_default(result->m_default, m_default);
    result->set_comparing_by_identity(is_comparing_by_identity());
    result->copy_entries(env, *this, true);
    return result;
}

Value HashObject::compact_in_place(Env *env) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    assert_not_frozen(env);
    auto handle = HashTableHandle::from(this);
    if (nat_rust_hash_compact_in_place(&handle))
        return this;
    return Value::nil();
}
}
