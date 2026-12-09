n <- 0L
repeat {
  n <- n + 1L
  if (n < 3L) {
    next
  }
  break
}
label <- switch("b", a = 1L, b = 2L, 0L)
