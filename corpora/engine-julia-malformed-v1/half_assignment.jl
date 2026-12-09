function setup(n)
    data = zeros(n)
    scale = 2 *
    for i in 1:n
        data[i] = i * 2
    end
    return data
end

result = setup(5)
println(result)
config = Dict("a" => 1)
limit =
