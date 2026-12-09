abstract type Animal end

struct Dog <: Animal
    name::String
end

struct Cat <: Animal
    name::String
    lives::Int
end

Cat(name) = Cat(name, 9)

speak(d::Dog) = "$(d.name) says woof"
speak(c::Cat) = "$(c.name) says meow ($(c.lives) lives)"
speak(::Animal) = "..."

function meet(a::Animal, b::Animal)
    println(speak(a), " / ", speak(b))
end

mutable struct Stack{T}
    items::Vector{T}
    Stack{T}() where {T} = new{T}(T[])
end

Base.push!(s::Stack, x) = (push!(s.items, x); s)
Base.pop!(s::Stack) = pop!(s.items)
Base.isempty(s::Stack) = isempty(s.items)
Base.length(s::Stack) = length(s.items)

function Base.iterate(s::Stack, state = length(s.items))
    state == 0 && return nothing
    return (s.items[state], state - 1)
end

struct Polynomial
    coeffs::Vector{Float64}
end

(p::Polynomial)(x) = sum(c * x^(i - 1) for (i, c) in enumerate(p.coeffs))

Base.getproperty(p::Polynomial, s::Symbol) =
    s === :degree ? length(getfield(p, :coeffs)) - 1 : getfield(p, s)

animals = Animal[Dog("Rex"), Cat("Tom")]
for a in animals
    println(speak(a))
end
meet(animals...)

s = Stack{Int}()
push!(s, 1)
push!(s, 2)
for item in s
    println(item)
end

poly = Polynomial([1.0, 0.0, 2.0])
println(poly(3.0), " degree ", poly.degree)
