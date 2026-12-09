public class Counter {
    private volatile int value;
    public synchronized int next() { return ++value; }
    public void await() throws InterruptedException { synchronized (this) { wait(10L); } }
}
