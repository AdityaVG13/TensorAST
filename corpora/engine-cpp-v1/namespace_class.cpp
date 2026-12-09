#include <string>
namespace editor {
class Config {
    std::string root_;
public:
    explicit Config(std::string root) : root_(std::move(root)) {}
    const std::string &root() const noexcept { return root_; }
};
}
