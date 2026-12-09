#include <string_view>
constexpr std::string_view page = R"html(<main title="Preview">
  <h1>Workspace</h1>
</main>)html";
std::string_view template_text() { return page; }
