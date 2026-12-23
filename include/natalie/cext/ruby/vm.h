#ifndef NATALIE_CEXT_RUBY_VM_H
#define NATALIE_CEXT_RUBY_VM_H

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ruby_vm_struct ruby_vm_t;
void ruby_vm_at_exit(void (*callback)(ruby_vm_t *));

#ifdef __cplusplus
}
#endif

#endif
