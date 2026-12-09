public static class Sums {
    public static int Total(int[] values) {
        var sum = 0;
        foreach (var value in values) { sum += value; }
        for (var i = 0; i < values.Length; i++) { sum += values[i]; }
        return sum;
    }
}
