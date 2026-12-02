#include <stdlib.h>

extern const char *nat_ruby_revision;

__attribute__((constructor)) static void set_test_revision(void) {
    const char *revision = getenv("NAT_TEST_RUBY_REVISION");
    if (revision)
        nat_ruby_revision = revision;
}
