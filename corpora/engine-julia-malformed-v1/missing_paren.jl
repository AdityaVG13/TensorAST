function norm3(x, y, z)
    return sqrt(x^2 + y^2 + z^2
end

values = map(v -> norm3(v, v, v), [1, 2, 3])
println("values: $(values")
total = sum(values
println(total)
