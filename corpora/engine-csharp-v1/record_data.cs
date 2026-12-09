using System.Collections.Generic;
public sealed record Workspace(string Name, IReadOnlyList<string> Files) {
    public int Size => Files.Count;
}
