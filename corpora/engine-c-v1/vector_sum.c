#include <stddef.h>
struct Vector { double x, y; };
double vector_sum(const struct Vector *items, size_t count) {
    double total = 0;
    for (size_t i = 0; i < count; ++i) { total += items[i].x + items[i].y; }
    return total;
}
