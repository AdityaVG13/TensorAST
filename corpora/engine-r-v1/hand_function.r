weighted_mean <- function(x, weights = rep(1, length(x))) {
  stopifnot(length(x) == length(weights))
  keep <- !is.na(x) & !is.na(weights)
  sum(x[keep] * weights[keep]) / sum(weights[keep])
}
weighted_mean(c(1, 3, NA), c(1, 2, 1))
