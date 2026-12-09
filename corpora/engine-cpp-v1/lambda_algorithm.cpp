#include <algorithm>
#include <vector>
void sort_by_size(std::vector<std::vector<int>> &rows) {
    std::stable_sort(rows.begin(), rows.end(), [](const auto &a, const auto &b) { return a.size() < b.size(); });
}
