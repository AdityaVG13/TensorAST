/* A small logging adapter; the caller owns the stream. */
#include <stdio.h>
void report(FILE *stream, const char *name, int count) {
    // Keep text separate from user data.
    fprintf(stream, "items for %s: %d", name, count);
    fputs(" done", stream);
}
