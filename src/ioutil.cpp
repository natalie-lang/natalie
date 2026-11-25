#include "natalie/ioutil.hpp"
#include "natalie.hpp"

namespace Natalie {

namespace ioutil {
    // If the `path` is not a string, but has #to_path, then
    // execute #to_path.  Otherwise if it has #to_str, then
    // execute #to_str.  Make sure the path or to_path result is a String
    // before continuing.
    // This is common to many functions in FileObject and DirObject
    StringObject *convert_using_to_path(Env *env, Value path) {
        if (!path.is_string() && path.respond_to(env, "to_path"_s))
            path = path.send(env, "to_path"_s);
        if (!path.is_string() && path.respond_to(env, "to_str"_s))
            path = path.to_str(env);
        path.assert_type(env, Object::Type::String, "String");
        return path.as_string();
    }

    // accepts io or io-like object for fstat
    // accepts path or string like object for stat
    int object_stat(Env *env, Value io, struct stat *sb) {
        if (io.is_io() || io.respond_to(env, "to_io"_s)) {
            auto file_desc = io.to_io(env)->fileno();
            return ::fstat(file_desc, sb);
        }

        io = convert_using_to_path(env, io);
        return ::stat(io.as_string()->c_str(), sb);
    }

    // Keep these layouts and values in sync with src/ioutil.rs.
    enum class AccessReadMode : uint8_t {
        None,
        Binary,
        Text,
    };

    struct AccessMode {
        int flags;
        AccessReadMode read_mode;
        size_t external_start;
        size_t external_length;
        size_t internal_start;
        size_t internal_length;
        bool has_external;
        bool has_internal;
    };

    extern "C" bool nat_rust_parse_access_mode(const char *, size_t, AccessMode *) noexcept;

    void flags_struct::parse_flags_obj(Env *env, Value flags_obj) {
        if (flags_obj.is_nil())
            return;

        m_has_mode = true;

        if (!flags_obj.is_integer() && !flags_obj.is_string()) {
            if (flags_obj.respond_to(env, "to_str"_s)) {
                flags_obj = flags_obj.to_str(env);
            } else if (flags_obj.respond_to(env, "to_int"_s)) {
                flags_obj = flags_obj.to_int(env);
            }
        }

        if (flags_obj.is_integer()) {
            m_flags = flags_obj.integer().to_nat_int_t();
            return;
        }

        if (!flags_obj.is_string())
            env->raise("TypeError", "no implicit conversion of {} into String", flags_obj.klass()->inspect_module());

        auto &mode = flags_obj.as_string()->string();
        AccessMode access;
        auto valid = nat_rust_parse_access_mode(mode.c_str(), mode.length(), &access);
        // As with String#split, trailing empty names are absent.
        auto has_internal = access.has_internal && access.internal_length > 0;
        auto has_external = access.has_external && (access.external_length > 0 || has_internal);
        if (has_external)
            m_external_encoding = EncodingObject::find_encoding(env, StringObject::create(mode.substring(access.external_start, access.external_length)));
        if (has_internal)
            m_internal_encoding = EncodingObject::find_encoding(env, StringObject::create(mode.substring(access.internal_start, access.internal_length)));
        if (!valid) {
            auto colon = mode.find(':');
            env->raise("ArgumentError", "invalid access mode {}", colon == -1 ? mode : mode.substring(0, colon));
        }
        if (access.read_mode == AccessReadMode::Binary)
            m_read_mode = flags_struct::read_mode::binary;
        else if (access.read_mode == AccessReadMode::Text)
            m_read_mode = flags_struct::read_mode::text;
        m_flags = access.flags;
    }

    void flags_struct::parse_mode(Env *env) {
        if (!m_kwargs) return;
        auto mode = m_kwargs->remove(env, "mode"_s);
        if (!mode || mode->is_nil()) return;
        if (has_mode())
            env->raise("ArgumentError", "mode specified twice");
        parse_flags_obj(env, mode.value());
    }

    void flags_struct::parse_flags(Env *env) {
        if (!m_kwargs) return;
        auto flags = m_kwargs->remove(env, "flags"_s);
        if (!flags || flags->is_nil()) return;
        m_flags |= static_cast<int>(flags->to_int(env).to_nat_int_t());
    }

    void flags_struct::parse_encoding(Env *env) {
        if (!m_kwargs) return;
        auto encoding_kwarg = m_kwargs->remove(env, "encoding"_s);
        if (!encoding_kwarg || encoding_kwarg->is_nil()) return;
        auto encoding = encoding_kwarg.value();
        if (m_external_encoding) {
            env->raise("ArgumentError", "encoding specified twice");
        } else if (m_kwargs->has_key(env, "external_encoding"_s)) {
            env->warn("Ignoring encoding parameter '{}', external_encoding is used", encoding.inspected(env));
        } else if (m_kwargs->has_key(env, "internal_encoding"_s)) {
            env->warn("Ignoring encoding parameter '{}', internal_encoding is used", encoding.inspected(env));
        } else if (encoding.is_encoding()) {
            m_external_encoding = encoding.as_encoding();
        } else {
            encoding = encoding.to_str(env);
            if (encoding.as_string()->include(":")) {
                Value colon = StringObject::create(":");
                auto encsplit = encoding.to_str(env)->split(env, colon).as_array();
                encoding = encsplit->ref(env, Value::integer(static_cast<nat_int_t>(0)));
                auto internal_encoding = encsplit->ref(env, Value::integer(static_cast<nat_int_t>(1)));
                m_internal_encoding = EncodingObject::find_encoding(env, internal_encoding);
            }
            m_external_encoding = EncodingObject::find_encoding(env, encoding);
        }
    }

    void flags_struct::parse_external_encoding(Env *env) {
        if (!m_kwargs) return;
        auto external_encoding_kwarg = m_kwargs->remove(env, "external_encoding"_s);
        if (!external_encoding_kwarg || external_encoding_kwarg->is_nil()) return;
        auto external_encoding = external_encoding_kwarg.value();
        if (m_external_encoding)
            env->raise("ArgumentError", "encoding specified twice");
        if (external_encoding.is_encoding()) {
            m_external_encoding = external_encoding.as_encoding();
        } else {
            m_external_encoding = EncodingObject::find_encoding(env, external_encoding.to_str(env));
        }
    }

    void flags_struct::parse_internal_encoding(Env *env) {
        if (!m_kwargs) return;
        auto internal_encoding_kwarg = m_kwargs->remove(env, "internal_encoding"_s);
        if (!internal_encoding_kwarg || internal_encoding_kwarg->is_nil()) return;
        auto internal_encoding = internal_encoding_kwarg.value();
        if (m_internal_encoding)
            env->raise("ArgumentError", "encoding specified twice");
        if (internal_encoding.is_encoding()) {
            m_internal_encoding = internal_encoding.as_encoding();
        } else {
            internal_encoding = internal_encoding.to_str(env);
            if (internal_encoding.as_string()->string() != "-") {
                m_internal_encoding = EncodingObject::find_encoding(env, internal_encoding);
                if (m_external_encoding == m_internal_encoding)
                    m_internal_encoding = nullptr;
            }
        }
    }

    void flags_struct::parse_textmode(Env *env) {
        if (!m_kwargs) return;
        auto textmode_kwarg = m_kwargs->remove(env, "textmode"_s);
        if (!textmode_kwarg || textmode_kwarg->is_nil()) return;
        auto textmode = textmode_kwarg.value();
        if (binmode()) {
            env->raise("ArgumentError", "both textmode and binmode specified");
        } else if (this->textmode()) {
            env->raise("ArgumentError", "textmode specified twice");
        }
        if (textmode.is_truthy())
            m_read_mode = flags_struct::read_mode::text;
    }

    void flags_struct::parse_binmode(Env *env) {
        if (!m_kwargs) return;
        auto binmode_kwarg = m_kwargs->remove(env, "binmode"_s);
        if (!binmode_kwarg || binmode_kwarg->is_nil()) return;
        auto binmode = binmode_kwarg.value();
        if (this->binmode()) {
            env->raise("ArgumentError", "binmode specified twice");
        } else if (textmode()) {
            env->raise("ArgumentError", "both textmode and binmode specified");
        }
        if (binmode.is_truthy())
            m_read_mode = flags_struct::read_mode::binary;
    }

    void flags_struct::parse_autoclose(Env *env) {
        if (!m_kwargs) {
            m_autoclose = true;
            return;
        }

        auto autoclose = m_kwargs->remove(env, "autoclose"_s);
        if (!autoclose) {
            m_autoclose = true;
            return;
        }

        m_autoclose = autoclose->is_truthy();
    }

    void flags_struct::parse_path(Env *env) {
        if (!m_kwargs) return;
        auto path = m_kwargs->remove(env, "path"_s);
        if (!path) return;
        m_path = convert_using_to_path(env, path.value());
    }

    flags_struct::flags_struct(Env *env, Value flags_obj, HashObject *kwargs)
        : m_kwargs(kwargs) {
        parse_flags_obj(env, flags_obj);
        parse_mode(env);
        parse_flags(env);
        m_flags |= O_CLOEXEC;
        parse_encoding(env);
        parse_external_encoding(env);
        parse_internal_encoding(env);
        parse_textmode(env);
        parse_binmode(env);
        parse_autoclose(env);
        parse_path(env);
        if (!m_external_encoding) {
            if (binmode()) {
                m_external_encoding = EncodingObject::get(Encoding::ASCII_8BIT);
            } else if (textmode()) {
                m_external_encoding = EncodingObject::get(Encoding::UTF_8);
            }
        }
        env->ensure_no_extra_keywords(m_kwargs);
    }

    mode_t perm_to_mode(Env *env, Value perm) {
        if (!perm.is_nil())
            return IntegerMethods::convert_to_int(env, perm);
        else
            return S_IRUSR | S_IWUSR | S_IRGRP | S_IWGRP | S_IROTH | S_IWOTH; // 0660 default
    }
}

}
