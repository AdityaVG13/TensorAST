#include <fstream>
#include <stdexcept>
int read_value(const char *path) {
    std::ifstream input(path);
    if (!input) throw std::runtime_error("open failed");
    int value{};
    input >> value;
    return value;
}
