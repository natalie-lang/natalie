#pragma once

#include "natalie.hpp"

#include <fcntl.h>

namespace Natalie {

namespace ioutil {
    // Utility Functions Common to File, Dir and Io
    StringObject *convert_using_to_path(Env *env, Value path);
    int object_stat(Env *env, Value io, struct stat *sb);
    // Keep this layout in sync with OpenOptions in ioutil.rs.
    struct OpenOptions {
        int flags;
        uint8_t read_mode;
        bool has_mode;
        bool autoclose;
        EncodingObject *external_encoding;
        EncodingObject *internal_encoding;
        StringObject *path;
    };

    // The options for opening a stream, parsed in Rust from a mode argument
    // and the open keywords.
    struct flags_struct {
        flags_struct(Env *env, Value flags_obj, HashObject *kwargs);

        bool has_mode() const { return m_options.has_mode; }
        int flags() const { return m_options.flags; }
        Optional<EncodingObject *> external_encoding() const {
            if (!m_options.external_encoding) return {};
            return m_options.external_encoding;
        }
        Optional<EncodingObject *> internal_encoding() const {
            if (!m_options.internal_encoding) return {};
            return m_options.internal_encoding;
        }
        bool binmode() const { return m_options.read_mode == 1; }
        bool textmode() const { return m_options.read_mode == 2; }
        StringObject *path() const { return m_options.path; }
        bool autoclose() const { return m_options.autoclose; }

    private:
        OpenOptions m_options { O_RDONLY, 0, false, false, nullptr, nullptr, nullptr };
    };
    mode_t perm_to_mode(Env *env, Value perm);
}

}
