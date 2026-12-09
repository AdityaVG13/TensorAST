#define magnitude(x) _Generic((x), int: abs_int, double: abs_real)(x)
int abs_int(int x) { return x < 0 ? -x : x; }
double abs_real(double x) { return x < 0 ? -x : x; }
_Static_assert(sizeof(int) >= 2, "int width");
int main(void) { return magnitude(-4); }
