import java.util.*;
public class Copies {
    public static <T extends Number & Comparable<T>> T first(List<? extends T> source) { return source.get(0); }
    public static <T> void copy(List<? super T> dest, List<? extends T> source) { dest.addAll(source); }
}
