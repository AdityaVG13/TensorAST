make_counter <- function(start = 0L) {
  value <- start
  function(step = 1L) { value <<- value + step; value }
}
counter <- make_counter()
vapply(seq_len(3), function(i) counter(i), integer(1))
