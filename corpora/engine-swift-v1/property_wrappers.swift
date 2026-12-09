@propertyWrapper
struct Clamped<Value: Comparable> {
    private var value: Value
    let range: ClosedRange<Value>

    init(wrappedValue: Value, _ range: ClosedRange<Value>) {
        self.range = range
        self.value = min(max(wrappedValue, range.lowerBound), range.upperBound)
    }

    var wrappedValue: Value {
        get { value }
        set { value = min(max(newValue, range.lowerBound), range.upperBound) }
    }

    var projectedValue: ClosedRange<Value> { range }
}

@propertyWrapper
struct UserDefault<T> {
    let key: String
    let defaultValue: T

    var wrappedValue: T {
        get {
            UserDefaults.standard.object(forKey: key) as? T ?? defaultValue
        }
        set {
            UserDefaults.standard.set(newValue, forKey: key)
        }
    }
}

struct Settings {
    @Clamped(0...100) var volume: Int = 50
    @UserDefault(key: "username", defaultValue: "guest") var username: String
    @available(*, deprecated, message: "use volume")
    var legacyVolume: Int { volume }
}

@resultBuilder
struct StringBuilder {
    static func buildBlock(_ parts: String...) -> String {
        parts.joined(separator: " ")
    }
}

@StringBuilder
func greeting(for name: String) -> String {
    "Hello"
    name
    "!"
}

var settings = Settings()
settings.volume = 150
print(settings.volume, settings.$volume)

@discardableResult
@inlinable
public func compute(_ x: Int) -> Int {
    x * x
}

struct Point: Hashable, Sendable {
    let x, y: Int
}
