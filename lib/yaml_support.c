// Flat wrappers around libyaml for lib/yaml.rs, so Rust doesn't depend on
// the layout of libyaml's structs.

#include <stdlib.h>
#include <string.h>
#include <yaml.h>

typedef struct {
    yaml_parser_t parser;
    yaml_token_t token;
    int has_token;
} nat_yaml_parser;

void *nat_yaml_parser_new(const unsigned char *input, size_t length) {
    nat_yaml_parser *parser = calloc(1, sizeof(nat_yaml_parser));
    if (!parser)
        return NULL;
    if (!yaml_parser_initialize(&parser->parser)) {
        free(parser);
        return NULL;
    }
    yaml_parser_set_input_string(&parser->parser, input, length);
    return parser;
}

// Scans the next token. The value stays valid until the next call. Returns
// the token type, which is YAML_NO_TOKEN on a scan error.
int nat_yaml_parser_next(void *pointer, const unsigned char **value, size_t *length, int *style) {
    nat_yaml_parser *parser = pointer;
    if (parser->has_token)
        yaml_token_delete(&parser->token);
    parser->has_token = 1;
    if (!yaml_parser_scan(&parser->parser, &parser->token)) {
        memset(&parser->token, 0, sizeof(parser->token));
        return YAML_NO_TOKEN;
    }
    if (parser->token.type == YAML_SCALAR_TOKEN) {
        *value = parser->token.data.scalar.value;
        *length = parser->token.data.scalar.length;
        *style = parser->token.data.scalar.style;
    } else {
        *value = NULL;
        *length = 0;
        *style = 0;
    }
    return parser->token.type;
}

void nat_yaml_parser_free(void *pointer) {
    nat_yaml_parser *parser = pointer;
    if (parser->has_token)
        yaml_token_delete(&parser->token);
    yaml_parser_delete(&parser->parser);
    free(parser);
}

typedef struct {
    yaml_emitter_t emitter;
    unsigned char *output;
    size_t length;
    size_t capacity;
} nat_yaml_emitter;

static int write_output(void *data, unsigned char *buffer, size_t size) {
    nat_yaml_emitter *emitter = data;
    if (emitter->length + size > emitter->capacity) {
        size_t capacity = emitter->capacity ? emitter->capacity : 1024;
        while (capacity < emitter->length + size)
            capacity *= 2;
        unsigned char *grown = realloc(emitter->output, capacity);
        if (!grown)
            return 0;
        emitter->output = grown;
        emitter->capacity = capacity;
    }
    memcpy(emitter->output + emitter->length, buffer, size);
    emitter->length += size;
    return 1;
}

void *nat_yaml_emitter_new(void) {
    nat_yaml_emitter *emitter = calloc(1, sizeof(nat_yaml_emitter));
    if (!emitter)
        return NULL;
    if (!yaml_emitter_initialize(&emitter->emitter)) {
        free(emitter);
        return NULL;
    }
    yaml_emitter_set_output(&emitter->emitter, write_output, emitter);
    return emitter;
}

static char *copy_text(const unsigned char *text, size_t length) {
    if (!text)
        return NULL;
    char *copy = malloc(length + 1);
    if (copy) {
        memcpy(copy, text, length);
        copy[length] = '\0';
    }
    return copy;
}

// Emits one event. `kind` is 0 for a scalar, 1/2 to start/end a sequence,
// 3/4 to start/end a mapping, 5 to begin the stream and document, and 6 to
// end them. Returns 0 on failure.
int nat_yaml_emit(void *pointer, int kind, const unsigned char *tag, size_t tag_length, const unsigned char *value,
    size_t length, int implicit, int quoted_implicit, int style) {
    nat_yaml_emitter *emitter = pointer;
    char *tag_text = copy_text(tag, tag_length);
    if (tag && !tag_text)
        return 0;
    yaml_event_t event;
    int ok = 1;
    switch (kind) {
    case 0:
        ok = yaml_scalar_event_initialize(&event, NULL, (yaml_char_t *)tag_text, (yaml_char_t *)(value ? value : (const unsigned char *)""),
            (int)length, implicit, quoted_implicit, (yaml_scalar_style_t)style);
        break;
    case 1:
        ok = yaml_sequence_start_event_initialize(&event, NULL, (yaml_char_t *)tag_text, implicit, (yaml_sequence_style_t)style);
        break;
    case 2:
        ok = yaml_sequence_end_event_initialize(&event);
        break;
    case 3:
        ok = yaml_mapping_start_event_initialize(&event, NULL, (yaml_char_t *)tag_text, implicit, (yaml_mapping_style_t)style);
        break;
    case 4:
        ok = yaml_mapping_end_event_initialize(&event);
        break;
    case 5:
        ok = yaml_stream_start_event_initialize(&event, YAML_UTF8_ENCODING) && yaml_emitter_emit(&emitter->emitter, &event)
            && yaml_document_start_event_initialize(&event, NULL, NULL, NULL, 0);
        break;
    case 6:
        ok = yaml_document_end_event_initialize(&event, 1) && yaml_emitter_emit(&emitter->emitter, &event)
            && yaml_stream_end_event_initialize(&event);
        break;
    default:
        ok = 0;
    }
    free(tag_text);
    return ok && yaml_emitter_emit(&emitter->emitter, &event);
}

const char *nat_yaml_emitter_problem(void *pointer) {
    nat_yaml_emitter *emitter = pointer;
    return emitter->emitter.problem ? emitter->emitter.problem : "unknown error";
}

const unsigned char *nat_yaml_emitter_output(void *pointer, size_t *length) {
    nat_yaml_emitter *emitter = pointer;
    *length = emitter->length;
    return emitter->output;
}

void nat_yaml_emitter_free(void *pointer) {
    nat_yaml_emitter *emitter = pointer;
    yaml_emitter_delete(&emitter->emitter);
    free(emitter->output);
    free(emitter);
}
