public interface IStore {
    string Name { get; }
    int Count();
    int Size() => Count();
}
public sealed class MemoryStore : IStore {
    public string Name { get; init; } = "memory";
    public int Count() { return 0; }
}
