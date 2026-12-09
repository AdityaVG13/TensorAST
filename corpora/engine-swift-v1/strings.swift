let greeting = "Hello, world!"
let name = "Swift"
let message = "Welcome to \(name), version \(5 + 4)"
let escaped = "Tab:\t newline:\n quote:\" backslash:\\"
let unicode = "\u{1F600} smile"

let poem = """
    Roses are red,
    Violets are \(color),
    "Quotes" are fine here.
    """

let raw = #"Raw strings ignore \n escapes"#
let rawInterp = #"Value: \#(value) and \(not)"#
let doubleRaw = ##"Contains "# inside"##
let regexLike = #"^\d{3}-\d{4}$"#

let multiRaw = #"""
    Line one with \#(name)
    Line two
    """#

func format(_ amount: Double, currency: String = "USD") -> String {
    let rounded = (amount * 100).rounded() / 100
    return "\(currency) \(rounded)"
}

func joined(_ parts: [String]) -> String {
    var output = ""
    for (index, part) in parts.enumerated() {
        if index > 0 {
            output += ", "
        }
        output += part.uppercased()
    }
    return output
}

let nested = "outer \("inner \(name)") end"
let empty = ""
let chars: [Character] = ["a", "b", "c"]
print(format(12.345))
print(joined(["x", "y", "z"]))
