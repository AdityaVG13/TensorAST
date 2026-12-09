void clear_matrix(unsigned rows, unsigned cols, int matrix[rows][cols]) {
    for (unsigned r = 0; r < rows; ++r)
        for (unsigned c = 0; c < cols; ++c)
            matrix[r][c] = r == c;
}
