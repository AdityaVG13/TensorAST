public class Status {
    public String label(int code) {
        return switch (code) {
            case 200, 201 -> "ok";
            case 404 -> "missing";
            default -> { yield "error:" + code; }
        };
    }
}
