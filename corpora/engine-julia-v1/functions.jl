"""
    area(r)

Compute the area of a circle with radius `r`.
"""
function area(r::Real)
    return π * r^2
end

square(x) = x * x

add(a, b=1) = a + b

function clamp_value(x; lo = 0, hi = 1)
    if x < lo
        return lo
    elseif x > hi
        return hi
    else
        return x
    end
end

function varargs(xs...)
    total = 0
    for x in xs
        total += x
    end
    total
end

function typed(x::T, y::T) where {T<:Number}
    x + y
end

compose(f, g) = x -> f(g(x))

anon = (a, b) -> a * b + 1

doubled = map(x -> 2x, [1, 2, 3])

result = map([1, 2, 3]) do v
    v^2 + 1
end

function mutate!(v::Vector{Int})
    v[1] = 0
    push!(v, 10)
    return v
end

inc = Base.Fix2(+, 1)
values = square.(1:5)
println(area(2.0), " ", clamp_value(3; hi = 2))
println(varargs(1, 2, 3), typed(1, 2))
