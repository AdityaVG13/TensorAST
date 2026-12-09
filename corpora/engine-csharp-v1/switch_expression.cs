public static class Codes {
    public static string Label(int code) {
        return code switch {
            200 or 201 => "ok",
            404 => "missing",
            _ => "error:" + code,
        };
    }
}
