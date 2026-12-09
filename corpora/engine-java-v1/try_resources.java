import java.io.*;
public class Reader {
    public String first(String path) throws IOException {
        try (var reader = new BufferedReader(new FileReader(path))) { return reader.readLine(); }
        catch (FileNotFoundException error) { return "missing"; }
        finally { System.out.flush(); }
    }
}
