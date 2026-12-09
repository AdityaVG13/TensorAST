using System.IO;
public static class Reader {
    public static string Load(string path) {
        try {
            using var stream = File.OpenText(path);
            return stream.ReadToEnd();
        } catch (IOException) {
            return string.Empty;
        }
    }
}
