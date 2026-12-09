public class Session {
    private int revision;
    public class Edit {
        public void apply() { Session.this.revision++; }
    }
    public static class Token { public final String text = "edit"; }
}
