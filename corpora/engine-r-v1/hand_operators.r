count = 1L
count + 1L -> next_count
next_count ->> global_count
values <- 1:4
total <- values |> sum()
keep <- values %in% c(1L, 4L)
obj@slot
