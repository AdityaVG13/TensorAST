#include <map>
#include <string>
unsigned count(const std::map<std::string, unsigned> &values) {
    unsigned total = 0;
    for (const auto &[name, value] : values) { if (!name.empty()) total += value; }
    return total;
}
