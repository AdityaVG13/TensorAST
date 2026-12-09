# Line comment at top
#= A block comment
   spanning lines =#

#=
Nested block comments:
#= inner comment =#
still the outer comment
=#

x = 1 # trailing comment
y = #= inline =# 2

function f(a #= first =#, b #= second =#)
    # body comment
    a + b #= trailing block =#
end

#==#
#= = =#
#= ### hashes ### =#
#= a = b == c =#

z = f(x, y) ## double hash
## section header
#= unicode → λ ∀ =#
println(z)
