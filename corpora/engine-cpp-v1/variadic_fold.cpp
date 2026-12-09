template <class... Values>
auto sum(Values... values) { return (values + ... + 0); }
template <class First, class... Rest>
constexpr unsigned count_types() { return 1 + sizeof...(Rest); }
static_assert(count_types<int, double>() == 2);
