class Vehicle {
    var currentSpeed = 0.0
    let wheels: Int

    init(wheels: Int) {
        self.wheels = wheels
    }

    convenience init() {
        self.init(wheels: 4)
    }

    var description: String {
        return "traveling at \(currentSpeed) mph"
    }

    func makeNoise() {
        // do nothing
    }
}

class Bicycle: Vehicle {
    var hasBasket = false

    override init(wheels: Int) {
        super.init(wheels: wheels)
    }

    override func makeNoise() {
        print("Ring ring")
    }

    override var description: String {
        return super.description + " on a bicycle"
    }
}

final class Train: Vehicle {
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private static var count = 0

    class func create() -> Train? {
        count += 1
        return nil
    }
}

open class Base {
    public internal(set) var value: Int = 0
    fileprivate let secret = "s"
    open func run() {}
}

let bike = Bicycle(wheels: 2)
bike.currentSpeed = 12.5
bike.makeNoise()
if let vehicle = bike as Vehicle? {
    print(vehicle.description)
}
if bike is Vehicle {
    print("is a vehicle")
}
let train = Train.create() as! Vehicle
