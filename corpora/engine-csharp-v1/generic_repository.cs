using System.Collections.Generic;
public class Repository<T> {
    private readonly Dictionary<string, T> values = new Dictionary<string, T>();
    public bool TryGet(string key, out T value) { return values.TryGetValue(key, out value); }
    public void Put(string key, T value) { values[key] = value; }
}
