module Geometry

using LinearAlgebra
using Statistics: mean, std
import Base: show, +
import Base.Iterators

export Vec2, norm2, centroid

struct Vec2
    x::Float64
    y::Float64
end

+(a::Vec2, b::Vec2) = Vec2(a.x + b.x, a.y + b.y)

norm2(v::Vec2) = sqrt(v.x^2 + v.y^2)

function centroid(points::AbstractVector{Vec2})
    n = length(points)
    sx = sum(p -> p.x, points)
    sy = sum(p -> p.y, points)
    return Vec2(sx / n, sy / n)
end

function show(io::IO, v::Vec2)
    print(io, "Vec2($(v.x), $(v.y))")
end

include("helpers.jl")

module Inner
    const SCALE = 2.0
    scale(x) = SCALE * x
end

baremodule Tiny
    f() = 1
end

end # module

using .Geometry
pts = [Geometry.Vec2(0, 0), Geometry.Vec2(2, 2)]
println(Geometry.centroid(pts))
println(Geometry.Inner.scale(3))
