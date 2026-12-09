#include <vector>
template <typename T>
T total(const std::vector<T> &values) {
    T result{};
    for (const auto &value : values) result += value;
    return result;
}
