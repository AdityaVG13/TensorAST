#include <stddef.h>
void copy_bytes(unsigned char *restrict dst, const unsigned char *restrict src, size_t n) {
    while (n--) *dst++ = *src++;
}
static volatile unsigned signal_count;
unsigned signals(void) { return signal_count; }
