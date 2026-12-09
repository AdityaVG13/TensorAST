public class Matrix {
    public static int diagonal(int[][] rows) {
        int result = 0;
        for (int i = 0; i < rows.length; i++) { if (i < rows[i].length) result += rows[i][i]; }
        for (int[] row : rows) { assert row != null : "missing row"; }
        return result;
    }
}
