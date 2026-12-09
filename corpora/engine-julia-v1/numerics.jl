i1 = 123
i2 = 1_000_000
h = 0xff
bin = 0b1010
oct = 0o755
f1 = 1.5
f2 = .5
f3 = 1e10
f4 = 2.5e-3
f5 = 1f0
f6 = 0x1p4
im_num = 3 + 4im
big_int = big(2)^100

function newton(f, df, x0; tol = 1e-10, maxiter = 50)
    x = x0
    for _ in 1:maxiter
        fx = f(x)
        abs(fx) < tol && return x
        x -= fx / df(x)
    end
    return x
end

root = newton(x -> x^2 - 2, x -> 2x, 1.0)

function mandelbrot(c; maxiter = 80)
    z = zero(c)
    for n in 1:maxiter
        abs2(z) > 4 && return n - 1
        z = z^2 + c
    end
    maxiter
end

grid = [mandelbrot(complex(r, i)) for i in -1.0:0.1:1.0, r in -2.0:0.1:0.5]

function trapezoid(f, a, b, n)
    h = (b - a) / n
    s = (f(a) + f(b)) / 2
    for k in 1:n-1
        s += f(a + k * h)
    end
    s * h
end

approx_pi = 4 * trapezoid(x -> sqrt(1 - x^2), 0.0, 1.0, 1000)
println(root, " ", approx_pi)
println(typemax(Int64), " ", eps(Float64))
