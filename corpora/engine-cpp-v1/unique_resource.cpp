#include <memory>
struct Buffer { unsigned size; };
std::unique_ptr<Buffer> make_buffer(unsigned size) {
    auto buffer = std::make_unique<Buffer>();
    buffer->size = size;
    return buffer;
}
