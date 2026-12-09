using System.Collections.Generic;
using System.Linq;
public static class Names {
    public static List<string> Clean(IEnumerable<string> input) {
        return input.Where(s => !string.IsNullOrWhiteSpace(s)).Select(s => s.Trim()).ToList();
    }
}
