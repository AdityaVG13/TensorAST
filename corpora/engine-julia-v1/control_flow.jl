function classify(n)
    if n < 0
        "negative"
    elseif n == 0
        "zero"
    else
        "positive"
    end
end

function collatz(n)
    steps = 0
    while n != 1
        if iseven(n)
            n = n ÷ 2
        else
            n = 3n + 1
        end
        steps += 1
    end
    return steps
end

for i in 1:5
    if i == 3
        continue
    end
    println(i)
end

for (i, v) in enumerate(["a", "b", "c"])
    println("$i => $v")
end

for i = 1:3, j = 1:2
    print(i * j, " ")
end

k = 0
while true
    global k += 1
    k > 10 && break
end

sign_str = k > 0 ? "pos" : "nonpos"

let a = 1, b = 2
    println(a + b)
end

begin
    local t = 5
    println(t)
end

try
    error("boom")
catch err
    println("caught: ", err)
finally
    println("done")
end

value = try
    parse(Int, "12")
catch
    -1
end
