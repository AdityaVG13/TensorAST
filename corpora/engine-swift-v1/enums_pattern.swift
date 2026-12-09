indirect enum Expr {
    case number(Int)
    case add(Expr, Expr)
    case multiply(Expr, Expr)
    case negate(Expr)
}

func evaluate(_ expr: Expr) -> Int {
    switch expr {
    case .number(let value):
        return value
    case let .add(lhs, rhs):
        return evaluate(lhs) + evaluate(rhs)
    case let .multiply(lhs, rhs):
        return evaluate(lhs) * evaluate(rhs)
    case .negate(let inner):
        return -evaluate(inner)
    }
}

enum Planet: Int, Comparable {
    case mercury = 1, venus, earth, mars

    static func < (lhs: Planet, rhs: Planet) -> Bool {
        lhs.rawValue < rhs.rawValue
    }

    var isInner: Bool {
        switch self {
        case .mercury, .venus, .earth, .mars: return true
        }
    }
}

enum Barcode {
    case upc(Int, Int, Int, Int)
    case qrCode(String)
}

let code = Barcode.upc(8, 85909, 51226, 3)

if case .upc(let system, _, _, let check) = code {
    print(system, check)
}

if case let .qrCode(text) = code, text.count > 3 {
    print(text)
}

let value: Any = 42
switch value {
case let n as Int where n > 40:
    print("big int \(n)")
case is String:
    print("string")
case let (x, y) as (Int, Int):
    print(x, y)
default:
    break
}

let grade = 85
switch grade {
case 90...:
    print("A")
case 80..<90:
    print("B")
case ..<80:
    print("C or below")
default:
    fallthrough
}

let expression = Expr.add(.number(2), .multiply(.number(3), .negate(.number(4))))
print(evaluate(expression))
