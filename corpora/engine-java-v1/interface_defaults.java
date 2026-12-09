public interface Resource extends AutoCloseable {
    String name();
    default boolean ready() { return !name().isEmpty(); }
    @Override void close();
}
