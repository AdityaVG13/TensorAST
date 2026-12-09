macro sayhello(name)
    return :(println("Hello, ", $name))
end

macro twice(ex)
    quote
        $(esc(ex))
        $(esc(ex))
    end
end

@sayhello "Julia"
@twice println("again")

@time sum(rand(1000))
@assert 1 + 1 == 2 "math is broken"
@inbounds for i in 1:10
    println(i)
end

@views a = b[1:3]
x = @elapsed sleep(0.01)

ex = :(a + b * c)
sym = :symbol
q = quote
    x = 1
    y = x + 2
end

dump(ex)
eval(ex)
Meta.parse("1 + 2")

@doc "Adds one" addone(x) = x + 1

@generated function gen(x)
    return :(x * 2)
end

@enum Color red green blue

Base.@kwdef struct Config
    size::Int = 10
    name::String = "default"
end

@test isapprox(0.1 + 0.2, 0.3)
@macroexpand @twice f()
@m(1, 2)
@show(x)
