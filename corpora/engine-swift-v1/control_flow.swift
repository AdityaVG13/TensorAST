func classify(_ values: [Int]) -> [String] {
    var result: [String] = []
    for value in values where value >= 0 {
        if value == 0 {
            result.append("zero")
        } else if value % 2 == 0 {
            result.append("even")
        } else {
            result.append("odd")
        }
    }
    return result
}

func countdown(from start: Int) {
    var n = start
    while n > 0 {
        print(n)
        n -= 1
    }
    repeat {
        n += 1
    } while n < 3
}

func describe(_ point: (Int, Int)) -> String {
    switch point {
    case (0, 0):
        return "origin"
    case (let x, 0):
        return "on x axis at \(x)"
    case (0, let y):
        return "on y axis at \(y)"
    case let (x, y) where x == y:
        return "diagonal"
    default:
        return "somewhere else"
    }
}

func firstNegative(in matrix: [[Int]]) -> (Int, Int)? {
    outer: for (i, row) in matrix.enumerated() {
        for (j, value) in row.enumerated() {
            if value < 0 {
                return (i, j)
            }
            if value > 100 {
                continue outer
            }
        }
    }
    return nil
}

func check(_ input: String?) -> Int {
    guard let input = input,
          let number = Int(input)
    else {
        return -1
    }
    let doubled = number * 2
    let bounded = doubled > 10 ? 10 : doubled
    return bounded
}

for i in 0..<5 {
    print(i)
}

for i in stride(from: 0, to: 10, by: 2) {
    print(i, terminator: " ")
}
