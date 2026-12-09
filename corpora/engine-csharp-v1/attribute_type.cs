using System;
[AttributeUsage(AttributeTargets.Class)]
public sealed class MarkerAttribute : Attribute {
    public MarkerAttribute(string name) { Name = name; }
    public string Name { get; }
}
[Marker("config")]
public sealed class Host { }
