public sealed class Outer {
    public sealed class Inner {
        public int Value { get; set; }
    }
    public Inner Make() { return new Inner { Value = 1 }; }
}
