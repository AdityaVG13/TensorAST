import java.util.*;
public class Repository<T> {
    private final Map<String, T> values = new HashMap<>();
    public Optional<T> get(String key) { return Optional.ofNullable(values.get(key)); }
    public void put(String key, T value) { values.put(key, value); }
}
