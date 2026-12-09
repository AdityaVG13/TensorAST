infix operator |>: AdditionPrecedence
infix operator <*>
prefix operator √
postfix operator !!

precedencegroup PowerPrecedence {
    higherThan: MultiplicationPrecedence
    associativity: right
}

infix operator **: PowerPrecedence

func |> <A, B>(value: A, transform: (A) -> B) -> B {
    return transform(value)
}

func ** (base: Double, exponent: Double) -> Double {
    return pow(base, exponent)
}

struct Vector {
    var x: Double
    var y: Double

    static func + (lhs: Vector, rhs: Vector) -> Vector {
        return Vector(x: lhs.x + rhs.x, y: lhs.y + rhs.y)
    }

    static func - (lhs: Vector, rhs: Vector) -> Vector {
        return Vector(x: lhs.x - rhs.x, y: lhs.y - rhs.y)
    }

    static prefix func - (v: Vector) -> Vector {
        return Vector(x: -v.x, y: -v.y)
    }

    static func += (lhs: inout Vector, rhs: Vector) {
        lhs = lhs + rhs
    }
}

let a = 3
let b = 4
let c = a + b * 2 - (a % b)
let d = a << 2 | b >> 1 & 0xFF ^ 7
let e = ~a
let f = a != b && a <= b || a >= b
let g = 2.0 ** 10
let h = 5 |> { $0 * 2 }
let range = 1...10
let half = 0..<5
let optionalChain = user?.address?.street
let unwrapped = user!.name
let identical = obj1 === obj2
let notIdentical = obj1 !== obj2
var counter = 0
counter += 1
counter -= 2
counter *= 3
counter /= 2
let isPositive = counter > 0
    && counter < 100
    || counter == -1
let total = a
    + b
    - c
let negative = -a
let flag = !isPositive
