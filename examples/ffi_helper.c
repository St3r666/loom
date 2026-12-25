/* Strict C11 helper linked into Loom programs with --link-c. */
#include <stdint.h>

int64_t loom_c_weighted_sum(int64_t a, int64_t b) {
    return a * 3 + b * 5;
}
