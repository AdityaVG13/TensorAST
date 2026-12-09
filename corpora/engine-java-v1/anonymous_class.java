import java.util.Comparator;
public class Ordering {
    public static final Comparator<String> BY_LENGTH = new Comparator<>() {
        @Override public int compare(String left, String right) { return Integer.compare(left.length(), right.length()); }
    };
}
