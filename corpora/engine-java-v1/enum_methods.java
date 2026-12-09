public enum Level {
    DEBUG(10), INFO(20), ERROR(40);
    private final int priority;
    Level(int priority) { this.priority = priority; }
    public boolean enabled(Level minimum) { return priority >= minimum.priority; }
}
