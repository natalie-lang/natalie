#pragma once

#include <mutex>
#include <stdlib.h>

#include "natalie/encodings.hpp"
#include "natalie/forward.hpp"
#include "natalie/gc.hpp"
#include "natalie/global_variable_info.hpp"
#include "natalie/value.hpp"

namespace Natalie {

namespace Rust {
    struct GlobalVariables;
    struct LoadedFiles;
}

extern "C" {
#include "onigmo.h"
}

extern "C" void *nat_rust_global_env() noexcept;

// A handle for the GlobalEnv cell, which src/global_env.rs allocates and
// lays out.
class GlobalEnv : public Cell {
public:
    static GlobalEnv *the() { return static_cast<GlobalEnv *>(nat_rust_global_env()); }

    // Keep in sync with GlobalEnvData in src/global_env.rs.
    struct Data {
        Rust::GlobalVariables *global_variables;
        ClassObject *Array;
        ClassObject *BasicObject;
        ClassObject *Binding;
        ClassObject *Class;
        ClassObject *Complex;
        ClassObject *Float;
        ClassObject *Hash;
        ClassObject *Integer;
        ClassObject *Module;
        ClassObject *Object;
        ClassObject *Random;
        ClassObject *Rational;
        ClassObject *Regexp;
        ClassObject *String;
        ClassObject *Symbol;
        ClassObject *Time;
        Natalie::Object *main_obj;
        Env *main_env;
        Rust::LoadedFiles *files;
        int method_cache_version;
        bool rescued;
        bool verbose;
        MethodVisibility top_level_method_visibility;
    };

    ~GlobalEnv();

    ClassObject *Array() { return data()->Array; }
    void set_Array(ClassObject *Array) { data()->Array = Array; }

    ClassObject *BasicObject() { return data()->BasicObject; }
    void set_BasicObject(ClassObject *BasicObject) { data()->BasicObject = BasicObject; }

    ClassObject *Binding() { return data()->Binding; }
    void set_Binding(ClassObject *Binding) { data()->Binding = Binding; }

    ClassObject *Class() { return data()->Class; }
    void set_Class(ClassObject *Class) { data()->Class = Class; }

    ClassObject *Complex() { return data()->Complex; }
    void set_Complex(ClassObject *Complex) { data()->Complex = Complex; }

    ClassObject *Float() { return data()->Float; }
    void set_Float(ClassObject *Float) { data()->Float = Float; }

    ClassObject *Hash() { return data()->Hash; }
    void set_Hash(ClassObject *Hash) { data()->Hash = Hash; }

    ClassObject *Integer() { return data()->Integer; }
    void set_Integer(ClassObject *Integer) { data()->Integer = Integer; }

    ClassObject *Module() { return data()->Module; }
    void set_Module(ClassObject *Module) { data()->Module = Module; }

    ClassObject *Object() { return data()->Object; }
    void set_Object(ClassObject *Object) { data()->Object = Object; }

    ClassObject *Random() { return data()->Random; }
    void set_Random(ClassObject *Random) { data()->Random = Random; }

    ClassObject *Rational() { return data()->Rational; }
    void set_Rational(ClassObject *Rational) { data()->Rational = Rational; }

    ClassObject *Regexp() { return data()->Regexp; }
    void set_Regexp(ClassObject *Regexp) { data()->Regexp = Regexp; }

    ClassObject *String() { return data()->String; }
    void set_String(ClassObject *String) { data()->String = String; }

    ClassObject *Symbol() { return data()->Symbol; }
    void set_Symbol(ClassObject *Symbol) { data()->Symbol = Symbol; }

    ClassObject *Time() { return data()->Time; }
    void set_Time(ClassObject *Time) { data()->Time = Time; }

    Natalie::Object *main_obj() { return data()->main_obj; }
    void set_main_obj(Natalie::Object *main_obj) { data()->main_obj = main_obj; }

    bool global_defined(Env *, SymbolObject *);
    Value global_get(Env *, SymbolObject *);
    Value global_set(Env *, SymbolObject *, Optional<Value>, bool = false);
    Value global_alias(Env *, SymbolObject *, SymbolObject *);
    const Rust::GlobalVariables *global_variables_table() const { return data()->global_variables; }
    void global_set_read_hook(Env *, SymbolObject *, bool, Rust::ReadGlobalHook);
    void global_set_write_hook(Env *, SymbolObject *, Rust::WriteGlobalHook);

    bool is_verbose() const { return data()->verbose; }
    void set_verbose(const bool verbose) { data()->verbose = verbose; }
    bool show_deprecation_warnings(Env *);

    void set_main_env(Env *main_env) { data()->main_env = main_env; }
    Env *main_env() { return data()->main_env; }

    bool rescued() const { return data()->rescued; }
    void set_rescued(bool rescued) { data()->rescued = rescued; }

    bool begin_require(Env *, SymbolObject *);
    void cancel_require(Env *, SymbolObject *);

    void set_interned_strings(StringObject **, size_t);

    int method_cache_version() const { return data()->method_cache_version; }
    void increment_method_cache_version() { data()->method_cache_version++; }

    friend class SymbolObject;

    void visit_children(Visitor &visitor) const;

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<GlobalEnv {h}>", this);
    }

    MethodVisibility top_level_method_visibility() { return data()->top_level_method_visibility; }
    void set_top_level_method_visibility(MethodVisibility visibility) { data()->top_level_method_visibility = visibility; }

private:
    GlobalEnv() = delete;
    Data *data() const { return reinterpret_cast<Data *>(reinterpret_cast<uintptr_t>(this) + 8); }
};
}
