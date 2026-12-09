#include <array>
constexpr unsigned factorial(unsigned n) { return n < 2 ? 1 : n * factorial(n - 1); }
constexpr std::array<unsigned, 4> values{1, 2, 3, factorial(4)};
static_assert(values[3] == 24, "factorial");
