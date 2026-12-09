let numbers = [5, 3, 8, 1, 9, 2]

let sorted = numbers.sorted { $0 < $1 }
let doubled = numbers.map { $0 * 2 }
let evens = numbers.filter { value in
    value % 2 == 0
}
let total = numbers.reduce(0, +)
let sum = numbers.reduce(0) { partial, next in partial + next }

let names = ["anna", "bob", "carol"]
    .map { $0.capitalized }
    .filter { !$0.isEmpty }
    .sorted(by: >)

func makeCounter() -> () -> Int {
    var count = 0
    return {
        count += 1
        return count
    }
}

func perform(_ work: @escaping () -> Void) {
    DispatchQueue.main.async {
        work()
    }
}

func fetch(completion: @escaping (Result<Data, Error>) -> Void) {
    perform { [weak self] in
        guard let self = self else { return }
        completion(.success(Data()))
    }
}

let transform: (Int, Int) -> Int = { (a: Int, b: Int) -> Int in
    return a * b + 1
}

let lookup = Dictionary(grouping: names, by: { $0.first! })
let compact = ["1", "x", "3"].compactMap(Int.init)
let isValid = names.allSatisfy { $0.count > 2 } && !names.isEmpty
let maybe = names.first ?? "nobody"

UIView.animate(withDuration: 0.3) {
    view.alpha = 0
} completion: { finished in
    view.removeFromSuperview()
}
