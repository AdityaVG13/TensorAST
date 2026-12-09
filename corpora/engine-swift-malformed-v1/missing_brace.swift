class Parser {
    var tokens: [String] = []

    func parse() -> Int {
        var count = 0
        for token in tokens {
            if token == "(" {
                count += 1
            } else if token == ")" {
                count -= 1
        }
        return count
    }

    func reset() {
        tokens.removeAll()
    }

let p = Parser()
print(p.parse())
