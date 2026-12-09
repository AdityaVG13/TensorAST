# Basic values and arithmetic
const MAX_ITERS = 100
const TOLERANCE = 1e-8

x = 42
y = 3.14
z = x + y * 2
w = (x - 1) / 4
neg = -x
power = 2^10
rem = 17 % 5
flag = true
nothing_value = nothing

name = "Julia"
greeting = "Hello, $name!"
summary = "x = $(x), y = $(round(y; digits = 2))"
ch = 'a'
newline = '\n'

a, b = 1, 2
a, b = b, a

total = 0
total += 5
total -= 2
total *= 3

is_big = x > 10 && y < 4.0
either = x == 0 || y != 0
cmp = 1 < x <= 100

r = 1:10
evens = 2:2:20
s = sum(r)
m = maximum(evens)

println(greeting)
println(summary)
@show s m
