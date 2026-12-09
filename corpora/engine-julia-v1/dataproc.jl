using Printf

struct Record
    id::Int
    name::String
    score::Float64
end

function parse_line(line::AbstractString)
    fields = split(strip(line), ',')
    length(fields) == 3 || throw(ArgumentError("bad line: $line"))
    id = parse(Int, fields[1])
    score = parse(Float64, fields[3])
    return Record(id, String(fields[2]), score)
end

function load(path)
    records = Record[]
    open(path, "r") do io
        for (lineno, line) in enumerate(eachline(io))
            lineno == 1 && continue
            isempty(strip(line)) && continue
            push!(records, parse_line(line))
        end
    end
    records
end

function stats(records)
    scores = [r.score for r in records]
    n = length(scores)
    mean = sum(scores) / n
    var = sum((s - mean)^2 for s in scores) / (n - 1)
    (mean = mean, std = sqrt(var), n = n)
end

function report(records)
    st = stats(records)
    @printf("n=%d mean=%.3f std=%.3f\n", st.n, st.mean, st.std)
    best = argmax(r -> r.score, records)
    println("best: $(best.name) with $(best.score)")
    groups = Dict{Char, Vector{Record}}()
    for r in records
        key = first(r.name)
        push!(get!(groups, key, Record[]), r)
    end
    for k in sort(collect(keys(groups)))
        names = join([r.name for r in groups[k]], ", ")
        println("  $k: $names")
    end
end

if abspath(PROGRAM_FILE) == @__FILE__
    report(load(ARGS[1]))
end
