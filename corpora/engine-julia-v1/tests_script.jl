using Test

include("../src/MyPkg.jl")
using .MyPkg

@testset "MyPkg" begin
    @testset "arithmetic" begin
        @test 1 + 1 == 2
        @test isapprox(sqrt(2)^2, 2; atol = 1e-12)
        @test_throws DomainError sqrt(-1)
    end

    @testset "strings" begin
        s = "abc"
        @test uppercase(s) == "ABC"
        @test occursin(r"b", s)
        @test "x=$(1 + 1)" == "x=2"
        @test_broken reverse(s) == s
    end

    @testset "collections $n" for n in (1, 5, 10)
        v = collect(1:n)
        @test length(v) == n
        @test sum(v) == n * (n + 1) ÷ 2
    end

    @testset "errors" begin
        err = try
            throw(ArgumentError("nope"))
        catch e
            e
        end
        @test err isa ArgumentError
        @test err.msg == "nope"
    end
end

function bench(f, n)
    t0 = time_ns()
    for _ in 1:n
        f()
    end
    (time_ns() - t0) / n
end

println("avg ns: ", bench(() -> rand(10), 100))
