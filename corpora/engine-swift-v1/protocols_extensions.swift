protocol Shape {
    var area: Double { get }
    var name: String { get set }
    func describe() -> String
}

extension Shape {
    func describe() -> String {
        return "\(name) with area \(area)"
    }
}

struct Circle: Shape {
    var radius: Double
    var name = "circle"

    var area: Double {
        get { .pi * radius * radius }
    }
}

struct Rectangle: Shape, CustomStringConvertible {
    var width, height: Double
    var name: String = "rect"

    var area: Double { width * height }

    var description: String {
        "Rectangle(\(width) x \(height))"
    }
}

extension Int {
    var squared: Int { self * self }

    func times(_ body: () -> Void) {
        for _ in 0..<self {
            body()
        }
    }
}

extension Array where Element == Int {
    func sum() -> Int {
        reduce(0, +)
    }
}

protocol Identifiable {
    associatedtype ID: Hashable
    var id: ID { get }
}

class Temperature {
    var celsius: Double = 0 {
        willSet {
            print("about to set \(newValue)")
        }
        didSet {
            if celsius > 100 {
                celsius = 100
            }
        }
    }

    var fahrenheit: Double {
        get {
            return celsius * 9 / 5 + 32
        }
        set {
            celsius = (newValue - 32) * 5 / 9
        }
    }
}

let shapes: [Shape] = [Circle(radius: 2), Rectangle(width: 3, height: 4)]
for shape in shapes {
    print(shape.describe())
}
3.times { print("hi") }
