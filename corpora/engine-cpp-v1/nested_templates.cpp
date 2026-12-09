#include <map>
#include <string>
#include <vector>
using Index = std::map<std::string, std::vector<std::pair<unsigned, unsigned>>>;
Index make_index() { return {{"main", {{1, 4}, {5, 8}}}}; }
