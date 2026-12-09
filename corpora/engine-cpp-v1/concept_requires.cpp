#include <concepts>
template <typename T>
concept Number = requires(T value) { value + value; value * value; };
template <Number T>
T square(T value) requires std::copyable<T> { return value * value; }
