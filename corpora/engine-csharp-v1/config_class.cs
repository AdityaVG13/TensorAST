namespace Editor.Config {
    public sealed class Config {
        public Config(string root) { Root = root; }
        public string Root { get; }
        public int Retries() { return 3; }
    }
}
