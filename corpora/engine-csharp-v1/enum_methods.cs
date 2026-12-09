public enum Status { Ok, Missing, Error }
public static class StatusText {
    public static string Label(Status status) {
        return status switch {
            Status.Ok => "ok",
            Status.Missing => "missing",
            _ => "error",
        };
    }
}
