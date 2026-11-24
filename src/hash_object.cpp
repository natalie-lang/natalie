#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "tm/recursion_guard.hpp"
#include "tm/vector.hpp"

namespace Natalie {

extern "C" void nat_rust_hash_table_init(void *) noexcept;
extern "C" void nat_rust_hash_table_drop(void *) noexcept;
extern "C" void nat_rust_hash_table_move(void *, void *) noexcept;
extern "C" void nat_rust_hash_table_clear(void *) noexcept;
extern "C" size_t nat_rust_hash_table_len(const void *) noexcept;
extern "C" size_t nat_rust_hash_table_capacity(const void *) noexcept;
extern "C" bool nat_rust_hash_table_reserve(void *, size_t, size_t) noexcept;
extern "C" bool nat_rust_hash_table_insert(void *, HashKey *, size_t) noexcept;
extern "C" void nat_rust_hash_table_remove(void *, HashKey *, size_t) noexcept;
struct HashTableHandle {
    const HashObject *owner;
    const void *table;
};
extern "C" Rust::Status nat_rust_hash_table_find(const HashTableHandle *, Env *, uint64_t, size_t, size_t, HashKey **, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_hash_clear_links(HashKey *, size_t) noexcept;

extern "C" void nat_rust_hash_key_init(void *, uint64_t, uint64_t, size_t) noexcept;
extern "C" void nat_rust_hash_key_copy(void *, const void *) noexcept;
extern "C" uint64_t nat_rust_hash_entry_key(const void *) noexcept;
extern "C" uint64_t nat_rust_hash_entry_value(const void *) noexcept;
extern "C" void nat_rust_hash_set_entry_value(void *, uint64_t) noexcept;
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

void HashKey::set_val(Value value) {
    nat_rust_hash_set_entry_value(m_data, nat_llvm_pack(value));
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
    this->m_is_comparing_by_identity = true;
    this->rehash(env);
    return this;
}

bool HashObject::is_comparing_by_identity() const {
    if (m_is_comparing_by_identity) {
        return true;
    } else {
        return false;
    }
}

Optional<Value> HashObject::get(Env *env, Value key) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    auto hash = generate_key_hash(env, key);
    if (auto *entry = find_entry(env, key, hash))
        return entry->val();
    return {};
}

HashKey *HashObject::find_entry(Env *env, Value key, size_t hash) {
    auto offset = m_key_list ? m_key_list->data_offset() : 0;
    // Keep the owning cell pointer on the stack across equality callbacks.
    HashTableHandle table { this, m_table.data };
    HashKey *entry;
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_table_find(&table, env, nat_llvm_pack(key), hash, offset, &entry, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return entry;
}

nat_int_t HashObject::generate_key_hash(Env *env, Value key) const {
    if (m_is_comparing_by_identity && !key.is_float() && !key.is_integer()) {
        auto obj = key.object();
        return TM::HashKeyHandler<void *>::hash(obj);
    } else {
        return key.send(env, "hash"_s).integer().to_nat_int_t();
    }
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

HashObject::HashObject(Env *env, const HashObject &other)
    : Object { other }
    , m_is_comparing_by_identity { other.m_is_comparing_by_identity } {
    nat_rust_hash_copy_default(m_default, other.m_default);
    for (auto node : other) {
        put(env, node.key(), node.val());
    }
}

HashObject &HashObject::operator=(HashObject &&other) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    Object::operator=(std::move(other));
    if (m_key_list)
        nat_rust_hash_clear_links(m_key_list, m_key_list->data_offset());
    nat_rust_hash_table_move(m_table.data, other.m_table.data);
    m_key_list = other.m_key_list;
    m_is_comparing_by_identity = other.m_is_comparing_by_identity;
    nat_rust_hash_copy_default(m_default, other.m_default);
    other.m_key_list = nullptr;
    return *this;
}

extern "C" Rust::Status nat_rust_hash_call_default_proc(Env *env, HashObject *hash, uint64_t proc, uint64_t key, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(proc).as_proc()->call(env, { hash, nat_llvm_unpack(key) }, nullptr));
    },
        native_exception, payload);
}

Value HashObject::get_default(Env *env, Optional<Value> key) {
    uint64_t argument = key ? nat_llvm_pack(key.value()) : 0;
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_get_default(env, this, m_default, key ? &argument : nullptr, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value HashObject::set_default(Env *env, Value value) {
    assert_not_frozen(env);
    nat_rust_hash_set_default(m_default, nat_llvm_pack(value));
    return value;
}

Value HashObject::default_value() {
    return nat_llvm_unpack(nat_rust_hash_default_value(m_default));
}

void HashObject::put(Env *env, Value key, Value val) {
    NAT_GC_GUARD_VALUE(key);
    NAT_GC_GUARD_VALUE(val);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    assert_not_frozen(env);
    if (!m_is_comparing_by_identity && key.is_string() && !key->is_frozen()) {
        key = key.as_string()->duplicate(env);
    }
    auto hash = generate_key_hash(env, key);
    auto *entry = find_entry(env, key, hash);
    if (entry) {
        entry->set_val(val);
    } else {
        if (m_iteration_depth != 0) {
            env->raise("RuntimeError", "can't add a new key into hash during iteration");
        }
        insert_entry(key, hash, val);
    }
}

bool HashObject::put_if_absent(Env *env, Value key, Value val) {
    NAT_GC_GUARD_VALUE(key);
    NAT_GC_GUARD_VALUE(val);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    assert_not_frozen(env);
    auto hash = generate_key_hash(env, key);
    if (find_entry(env, key, hash))
        return false;
    if (m_iteration_depth != 0)
        env->raise("RuntimeError", "can't add a new key into hash during iteration");

    insert_entry(key, hash, val);
    return true;
}

Optional<Value> HashObject::remove(Env *env, Value key) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    auto hash = generate_key_hash(env, key);
    if (auto *node = find_entry(env, key, hash)) {
        nat_rust_hash_table_remove(m_table.data, node, node->data_offset());
        key_list_remove_node(node);
        return node->val();
    } else {
        return {};
    }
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

extern "C" void nat_rust_hash_link_key(HashKey **head, HashKey *node, size_t data_offset) noexcept;
extern "C" void nat_rust_hash_unlink_key(HashKey **head, HashKey *node, size_t data_offset) noexcept;
extern "C" HashKey *nat_rust_hash_next_key(HashKey *head, HashKey *node, size_t data_offset) noexcept;

void HashObject::insert_entry(Value key, nat_int_t hash, Value val) {
    auto *node = HashKey::create(key, val, hash);
    // The lookup already checked Ruby equality. Publish the new node to the
    // table by identity before linking it into the iteration order.
    if (!nat_rust_hash_table_insert(m_table.data, node, node->data_offset()))
        throw std::bad_alloc {};
    nat_rust_hash_link_key(&m_key_list, node, node->data_offset());
}

void HashObject::key_list_remove_node(HashKey *node) {
    nat_rust_hash_unlink_key(&m_key_list, node, node->data_offset());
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

// Hash[]
Value HashObject::square_new(Env *env, ClassObject *klass, Args &&args) {
    if (args.size() == 0) {
        return HashObject::create(klass);
    } else if (args.size() == 1) {
        Value value = args[0];
        if (!value.is_hash() && value.respond_to(env, "to_hash"_s))
            value = value.to_hash(env);
        if (value.is_hash()) {
            auto hash = HashObject::create(env, *value.as_hash());
            nat_rust_hash_set_default(hash->m_default, NIL_VALUE);
            hash->m_is_comparing_by_identity = false;
            hash->m_klass = klass;
            return hash;
        } else {
            if (!value.is_array() && value.respond_to(env, "to_ary"_s))
                value = value.to_ary(env);
            if (value.is_array()) {
                HashObject *hash = HashObject::create(klass);
                size_t idx = 0;
                for (auto &pair : *value.as_array()) {
                    if (!pair.is_array()) {
                        const auto klass = pair.is_nil() || pair.is_true() || pair.is_false() ? pair.inspected(env) : pair.klass()->inspected(env);
                        env->raise("ArgumentError", "wrong element type {} at {} (expected array)", klass, idx);
                    }
                    idx++;
                    size_t size = pair.as_array()->size();
                    if (size < 1 || size > 2) {
                        env->raise("ArgumentError", "invalid number of elements ({} for 1..2)", size);
                    }
                    Value key = (*pair.as_array())[0];
                    Value value = size == 1 ? Value::nil() : (*pair.as_array())[1];
                    hash->put(env, key, value);
                }
                return hash;
            }
        }
    }
    if (args.size() % 2 != 0) {
        env->raise("ArgumentError", "odd number of arguments for Hash");
    }
    HashObject *hash = HashObject::create(klass);
    for (size_t i = 0; i < args.size(); i += 2) {
        Value key = args[i];
        Value value = args[i + 1];
        hash->put(env, key, value);
    }
    return hash;
}

Value HashObject::inspect(Env *env) {
    TM::RecursionGuard guard { this };

    return guard.run([&](bool is_recursive) {
        if (is_recursive)
            return StringObject::create("{...}");
        StringObject *out = StringObject::create("{");
        size_t last_index = size() - 1;
        size_t index = 0;

        auto to_s = [env](Value obj) {
            if (obj.is_string())
                return obj.as_string();
            if (obj.respond_to(env, "to_s"_s))
                obj = obj.send(env, "to_s"_s);
            else
                obj = StringObject::create("?");
            if (!obj.is_string())
                obj = StringObject::format("#<{}:{}>", obj.klass()->inspect_module(), String::hex(object_id(obj), String::HexFormat::LowercaseAndPrefixed));
            return obj.as_string();
        };

        for (HashKey &node : *this) {
            if (node.key().is_symbol()) {
                SymbolObject *key = node.key().as_symbol();
                StringObject *key_repr = nullptr;
                if (key->is_invalid_name()) {
                    key_repr = key->inspect(env)->delete_prefix(env, StringObject::create(":")).as_string();
                } else {
                    key_repr = key->to_s(env);
                }
                out->append(key_repr);
                out->append(": ");
            } else {
                StringObject *key_repr = to_s(node.key().send(env, "inspect"_s));
                out->append(key_repr);
                out->append(" => ");
            }
            StringObject *val_repr = to_s(node.val().send(env, "inspect"_s));
            out->append(val_repr);
            if (index < last_index) {
                out->append(", ");
            }
            index++;
        }

        out->append_char('}');
        return out;
    });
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

Value HashObject::refeq(Env *env, Value key, Value val) {
    put(env, key, val);
    return val;
}

Value HashObject::rehash(Env *env) {
    assert_not_frozen(env);

    auto copy = HashObject::create(env, *this);
    HashObject::operator=(std::move(*copy));

    return this;
}

Value HashObject::replace(Env *env, Value other) {
    assert_not_frozen(env);

    auto other_hash = other.to_hash(env);
    if (this == other_hash)
        return this;

    m_is_comparing_by_identity = other_hash->m_is_comparing_by_identity;

    clear(env);
    for (auto node : *other_hash) {
        put(env, node.key(), node.val());
    }
    nat_rust_hash_copy_default(m_default, other_hash->m_default);
    return this;
}

Value HashObject::delete_if(Env *env, Block *block) {
    if (!block) {
        Block *size_block = Block::create(*env, this, HashObject::size_fn, 0);
        return send(env, "enum_for"_s, { "delete_if"_s }, size_block);
    }

    return iterate(env, block, Iteration::DeleteIf);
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

Value HashObject::dig(Env *env, Args &&args) {
    return Rust::dig(env, this, args);
}

Value HashObject::size(Env *env) const {
    return IntegerMethods::from_size_t(env, size());
}

bool HashObject::eq(Env *env, Value other_value, SymbolObject *method_name) {
    auto lambda = [&](bool is_recursive) -> bool {
        if (!other_value.is_hash())
            return false;

        HashObject *other = other_value.as_hash();
        if (size() != other->size())
            return false;

        if (is_recursive)
            return true;

        for (HashKey &node : *this) {
            auto other_optional_val = other->get(env, node.key());
            if (!other_optional_val)
                return false;

            auto other_val = other_optional_val.value();

            if (node.val() == other_val)
                continue;

            if (node.val().send(env, method_name, { other_val }).is_falsey())
                return false;
        }

        return true;
    };

    if (!other_value.has_heap_object())
        return lambda(false);

    TM::PairedRecursionGuard guard { this, other_value.object() };
    return guard.run(lambda);
}

bool HashObject::eq(Env *env, Value other_value) {
    return eq(env, other_value, "=="_s);
}

bool HashObject::eql(Env *env, Value other_value) {
    return eq(env, other_value, "eql?"_s);
}

bool HashObject::gte(Env *env, Value other) {
    auto other_hash = other.to_hash(env);

    for (auto &node : *other_hash) {
        auto value = get(env, node.key());
        if (!value || value->send(env, "=="_s, { node.val() }).is_false()) {
            return false;
        }
    }
    return true;
}

bool HashObject::gt(Env *env, Value other) {
    auto other_hash = other.to_hash(env);

    return gte(env, other) && other_hash->size() != size();
}

bool HashObject::lte(Env *env, Value other) {
    auto other_hash = other.to_hash(env);

    for (auto &node : *this) {
        auto value = other_hash->get(env, node.key());
        if (!value || value->send(env, "=="_s, { node.val() }).is_false()) {
            return false;
        }
    }
    return true;
}

bool HashObject::lt(Env *env, Value other) {
    auto other_hash = other.to_hash(env);

    return lte(env, other) && other_hash->size() != size();
}

Value HashObject::each(Env *env, Block *block) {
    if (!block) {
        Block *size_block = Block::create(*env, this, HashObject::size_fn, 0);
        return send(env, "enum_for"_s, { "each"_s }, size_block);
    }

    return iterate(env, block, Iteration::Each);
}

struct HashIterationHandle {
    HashObject *owner;
    HashKey *const *head;
    size_t *depth;
    size_t data_offset;

    static HashIterationHandle from(HashObject *hash) {
        auto *head = hash->m_key_list;
        return { hash, &hash->m_key_list, &hash->m_iteration_depth, head ? head->data_offset() : 0 };
    }
};
extern "C" Rust::Status nat_rust_hash_iterate(Env *, Block *, const HashIterationHandle *, bool pair_as_array, bool delete_truthy, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_hash_delete_iteration_key(Env *env, HashObject *hash, uint64_t key, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        hash->delete_key(env, nat_llvm_unpack(key), nullptr);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

Value HashObject::iterate(Env *env, Block *block, Iteration iteration) {
    if (iteration != Iteration::Each)
        assert_not_frozen(env);
    if (!m_key_list)
        return this;
    auto handle = HashIterationHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_iterate(env, block, &handle, iteration == Iteration::Each, iteration == Iteration::DeleteIf, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return this;
}

Value HashObject::except(Env *env, Args &&args) {
    HashObject *new_hash = HashObject::create();
    if (is_comparing_by_identity())
        new_hash->m_is_comparing_by_identity = true;
    for (auto &node : *this) {
        new_hash->put(env, node.key(), node.val());
    }

    for (size_t i = 0; i < args.size(); i++) {
        new_hash->remove(env, args[i]);
    }
    return new_hash;
}

extern "C" Rust::Status nat_rust_hash_fetch(Env *, Block *, std::exception_ptr *, HashObject *, uint64_t key, const uint64_t *default_value, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_hash_fetch_values(Env *, Block *, std::exception_ptr *, HashObject *, ArrayObject *, const Args *, size_t count, uint64_t *payload) noexcept;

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

Value HashObject::fetch(Env *env, Value key, Optional<Value> default_value, Block *block) {
    uint64_t fallback = default_value ? nat_llvm_pack(default_value.value()) : 0;
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_fetch(env, block, &native_exception, this, nat_llvm_pack(key), default_value ? &fallback : nullptr, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value HashObject::fetch_values(Env *env, Args &&args, Block *block) {
    auto count = args.size();
    auto *result = ArrayObject::create(count);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_fetch_values(env, block, &native_exception, this, result, &args, count, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

Value HashObject::keys(Env *env) {
    ArrayObject *array = ArrayObject::create(size());
    for (HashKey &node : *this) {
        array->push(node.key());
    }
    return array;
}

Value HashObject::keep_if(Env *env, Block *block) {
    if (!block) {
        Block *size_block = Block::create(*env, this, HashObject::size_fn, 0);
        return send(env, "enum_for"_s, { "keep_if"_s }, size_block);
    }

    return iterate(env, block, Iteration::KeepIf);
}

extern "C" Rust::Status nat_rust_hash_to_h(Env *, Block *, const HashIterationHandle *, HashObject *, std::exception_ptr *, uint64_t *) noexcept;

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

extern "C" Rust::Status nat_rust_hash_store_pair(Env *env, HashObject *destination, uint64_t key, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        destination->put(env, nat_llvm_unpack(key), nat_llvm_unpack(value));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

Value HashObject::to_h(Env *env, Block *block) {
    if (!block) {
        if (m_klass == GlobalEnv::the()->Hash()) {
            return this;
        } else {
            auto res = duplicate(env).as_hash();
            res->m_klass = GlobalEnv::the()->Hash();
            return res;
        }
    }

    auto copy = HashObject::create();
    auto handle = HashIterationHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_to_h(env, block, &handle, copy, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return copy;
}

Value HashObject::values(Env *env) {
    ArrayObject *array = ArrayObject::create(size());
    for (HashKey &node : *this) {
        array->push(node.val());
    }
    return array;
}

Value HashObject::hash(Env *env) {
    TM::RecursionGuard guard { this };
    return guard.run([&](bool is_recursive) {
        if (is_recursive)
            return Value { Value::nil() };

        HashBuilder hash { 10889, false };
        auto hash_method = "hash"_s;

        for (HashKey &node : *this) {
            HashBuilder entry_hash {};
            bool any_change = false;

            auto value = node.val();
            if (!eql(env, value)) {
                auto value_hash = value.send(env, hash_method);

                if (!value_hash.is_nil()) {
                    entry_hash.append(IntegerMethods::convert_to_nat_int_t(env, value_hash));
                    any_change = true;
                }
            }

            auto key = node.key();
            if (!eql(env, key)) {
                auto key_hash = key.send(env, hash_method);

                if (!key_hash.is_nil()) {
                    entry_hash.append(IntegerMethods::convert_to_nat_int_t(env, key_hash));
                    any_change = true;
                }
            }

            if (any_change)
                hash.append(entry_hash.digest());
        }

        return Value::integer(hash.digest());
    });
}

bool HashObject::has_key(Env *env, Value key) {
    return get(env, key).has_value();
}

bool HashObject::has_value(Env *env, Value value) {
    for (auto &node : *this) {
        if (node.val().send(env, "=="_s, { value }).is_true()) {
            return true;
        }
    }
    return false;
}

Value HashObject::merge(Env *env, Args &&args, Block *block) {
    return duplicate(env).as_hash()->merge_in_place(env, std::move(args), block);
}

extern "C" Rust::Status nat_rust_hash_merge(Env *, Block *, HashObject *, const Args *, size_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_hash_merge_source(Env *env, uint64_t argument, HashIterationHandle *source, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        *source = HashIterationHandle::from(nat_llvm_unpack(argument).to_hash(env));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

Value HashObject::merge_in_place(Env *env, Args &&args, Block *block) {
    assert_not_frozen(env);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_merge(env, block, this, &args, args.size(), &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return this;
}

Value HashObject::slice(Env *env, Args &&args) {
    auto new_hash = HashObject::create();
    if (is_comparing_by_identity())
        new_hash->m_is_comparing_by_identity = true;
    for (size_t i = 0; i < args.size(); i++) {
        Value key = args[i];
        auto value = this->get(env, key);
        if (value)
            new_hash->put(env, key, value.value());
    }
    return new_hash;
}

void HashObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    visitor.visit(m_key_list);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_hash_trace_default(m_default, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

Value HashObject::compact(Env *env) {
    auto new_hash = HashObject::create();
    nat_rust_hash_copy_default(new_hash->m_default, m_default);
    new_hash->m_is_comparing_by_identity = m_is_comparing_by_identity;
    for (auto &entry : *this) {
        if (!entry.val().is_nil())
            new_hash->put(env, entry.key(), entry.val());
    }
    return new_hash;
}

Value HashObject::compact_in_place(Env *env) {
    assert_not_frozen(env);
    auto to_remove = TM::Vector<Value> {};
    for (auto &entry : *this) {
        if (entry.val().is_nil())
            to_remove.push(entry.key());
    }
    for (auto key : to_remove)
        remove(env, key);
    if (to_remove.is_empty())
        return Value::nil();
    return this;
}
}
