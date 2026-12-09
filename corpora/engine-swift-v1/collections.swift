var fruits = ["apple", "banana", "cherry"]
fruits.append("date")
fruits.insert("avocado", at: 1)
fruits.remove(at: 0)

var scores: [String: Int] = [
    "alice": 90,
    "bob": 85,
    "carol": 77,
]
scores["dave"] = 60
scores.removeValue(forKey: "bob")

for (name, score) in scores.sorted(by: { $0.value > $1.value }) {
    print("\(name): \(score)")
}

let unique: Set<Int> = [1, 2, 3, 2, 1]
let matrix = [[1, 2, 3], [4, 5, 6]]
let flat = matrix.flatMap { $0 }
let first = fruits.first
let last = fruits[fruits.count - 1]
let slice = fruits[1...2]
let prefix = fruits.prefix(2)
let tuple = (code: 404, message: "Not Found")
print(tuple.code, tuple.0)

let grouped = Dictionary(uniqueKeysWithValues: zip(fruits, 1...))
let lengths = fruits.map(\.count)
let contains = fruits.contains(where: { $0.hasPrefix("b") })
let index = fruits.firstIndex(of: "cherry") ?? -1

var queue: [Int] = []
queue += [1, 2, 3]
while let next = queue.first {
    queue.removeFirst()
    if next.isMultiple(of: 2) {
        continue
    }
    print(next)
}

let empty: [String] = []
let emptyDict = [String: Double]()
let nestedOptional: Int?? = .some(nil)
let byLength = fruits.sorted { lhs, rhs in
    lhs.count < rhs.count
}
