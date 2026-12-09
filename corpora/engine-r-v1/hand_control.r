totals <- numeric(5)
for (i in seq_along(totals)) {
  if (i %% 2 == 0) { totals[i] <- i^2 } else { totals[i] <- -i }
}
while (sum(totals) < 10) totals <- totals + 1
