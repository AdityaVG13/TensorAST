function process(items)
    total = 0
    for item in items
        if item > 0
            total += item
        end
    # missing end for the for loop
    return total
end

struct Pair2
    a::Int
    b::Int

println(process([1, -2, 3]))
