v = [1, 2, 3, 4]
row = [1 2 3]
mat = [1 2; 3 4]
mat3 = [1 2 3
        4 5 6
        7 8 9]
empty_vec = Int[]
typed = Float64[1, 2, 3]
nested = [[1, 2], [3, 4]]
tup = (1, "two", 3.0)
named = (a = 1, b = 2)
single = (1,)

first_el = v[1]
last_el = v[end]
slice = v[2:end-1]
elem = mat[2, 1]
col = mat[:, 1]
v[1] = 10
mat[1, :] .= 0

squares = [x^2 for x in 1:10]
evens = [x for x in 1:20 if iseven(x)]
pairs = [(i, j) for i in 1:3, j in 1:3]
gen = (x * 2 for x in v)
total = sum(x for x in v if x > 1)

d = Dict("a" => 1, "b" => 2)
d["c"] = 3
haskey(d, "a")
for (k, val) in d
    println(k, " => ", val)
end

s = Set([1, 2, 2, 3])
push!(v, 5)
append!(v, [6, 7])
sorted = sort(v; rev = true)
filtered = filter(isodd, v)
reduced = reduce(+, v; init = 0)
broadcast_add = v .+ 1
broadcast_fn = sin.(v) .* 2
zipped = collect(zip(v, v))
splat = max(v...)
A = zeros(3, 3)
A[diagind(A)] .= 1
B = A'
C = A * B
