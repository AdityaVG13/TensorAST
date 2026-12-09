# Summarize measurements by group
measurements <- data.frame(group = c("a", "a", "b"), value = c(2, 4, 9))
result <- aggregate(value ~ group, data = measurements, FUN = mean)
print(result)
