struct Item {
    var name: String
    var price: Double
}

func total(_ items: [Item]) -> Double {
    let tax =
    var sum = 0.0
    for item in items {
        sum += item.price
    }
    return sum * tax
}

let items = [Item(name: "a", price: 1.5)]
print(total(items))
