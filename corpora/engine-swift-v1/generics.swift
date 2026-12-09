protocol Container {
    associatedtype Item
    var count: Int { get }
    mutating func append(_ item: Item)
    subscript(i: Int) -> Item { get }
}

struct Stack<Element>: Container {
    private var items: [Element] = []

    var count: Int { items.count }

    mutating func push(_ item: Element) {
        items.append(item)
    }

    mutating func pop() -> Element? {
        return items.popLast()
    }

    mutating func append(_ item: Element) {
        push(item)
    }

    subscript(i: Int) -> Element {
        return items[i]
    }
}

extension Stack where Element: Equatable {
    func contains(_ item: Element) -> Bool {
        return items.contains(item)
    }
}

func allEqual<C: Container>(_ container: C) -> Bool
    where C.Item: Equatable
{
    guard container.count > 1 else { return true }
    for i in 1..<container.count {
        if container[i] != container[0] {
            return false
        }
    }
    return true
}

func swapValues<T>(_ a: inout T, _ b: inout T) {
    let temp = a
    a = b
    b = temp
}

typealias Pair<T> = (first: T, second: T)
typealias Handler = (String) throws -> Void

struct Box<Value> {
    var value: Value
    func map<U>(_ f: (Value) -> U) -> Box<U> {
        return Box<U>(value: f(value))
    }
}

let boxes: [Box<Int>] = [Box(value: 1), Box(value: 2)]
let dict: [String: [Int]] = ["a": [1, 2], "b": []]
let optionalArray: [Int?]? = nil
var stack = Stack<String>()
stack.push("x")
