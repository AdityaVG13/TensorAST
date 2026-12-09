import java.util.List;
public record Workspace(String name, List<String> files) {
    public Workspace { files = List.copyOf(files); }
    public int size() { return files.size(); }
}
