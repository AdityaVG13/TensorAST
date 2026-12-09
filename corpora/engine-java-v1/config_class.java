package editor.config;
import java.nio.file.Path;
public final class Config {
    private final Path root;
    public Config(Path root) { this.root = root; }
    public Path root() { return root; }
}
