abstract type Shape end

struct Circle <: Shape
    radius::Float64
end

struct Rect <: Shape
    w::Float64
    h::Float64
end

mutable struct Counter
    count::Int
    label::String
end

struct Point{T<:Real}
    x::T
    y::T
end

Point(x::T) where {T} = Point{T}(x, zero(T))

primitive type MyByte 8 end

const Maybe{T} = Union{T, Nothing}

area(c::Circle) = π * c.radius^2
area(r::Rect) = r.w * r.h

function Base.show(io::IO, p::Point)
    print(io, "Point(", p.x, ", ", p.y, ")")
end

Base.:+(a::Point, b::Point) = Point(a.x + b.x, a.y + b.y)

function increment!(c::Counter)
    c.count += 1
    c
end

shapes = Shape[Circle(1.0), Rect(2.0, 3.0)]
total = sum(area, shapes)

p = Point(1, 2)
q = Point{Float64}(0.5, 1.5)
c = Counter(0, "clicks")
increment!(c)

isa(p, Point) && println("a point")
typeof(q) <: Point
v::Vector{Maybe{Int}} = [1, nothing, 3]
d = Dict{String, Vector{Int}}()
