import java.util.List;
import java.util.stream.Collectors;
public class Names {
    public List<String> clean(List<String> input) {
        return input.stream().filter(s -> !s.isBlank()).map(String::trim).collect(Collectors.toList());
    }
}
