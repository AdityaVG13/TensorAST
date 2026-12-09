import Foundation

/// A user of the application.
struct User: Codable, Equatable {
    let id: UUID
    var name: String
    var email: String?
    var age: Int = 0
    private(setset) var tags: [String] = []

    init(id: UUID = UUID(), name: String, email: String? = nil) {
        self.id = id
        self.name = name
        self.email = email
    }

    var displayName: String {
        if let email = email, !email.isEmpty {
            return "\(name) <\(email)>"
        }
        return name
    }

    mutating func addTag(_ tag: String) {
        guard !tags.contains(tag) else { return }
        tags.append(tag)
    }

    static func == (lhs: User, rhs: User) -> Bool {
        return lhs.id == rhs.id
    }
}

enum Role: String, CaseIterable {
    case admin
    case editor = "edit"
    case viewer

    var canWrite: Bool {
        switch self {
        case .admin, .editor:
            return true
        case .viewer:
            return false
        }
    }
}

final class Account {
    weak var delegate: AccountDelegate?
    private var users: [UUID: User] = [:]
    lazy var formatter: DateFormatter = {
        let f = DateFormatter()
        f.dateStyle = .medium
        return f
    }()

    func add(_ user: User) {
        users[user.id] = user
        delegate?.accountDidChange(self)
    }

    func user(named name: String) -> User? {
        return users.values.first { $0.name == name }
    }

    deinit {
        print("account released")
    }
}

protocol AccountDelegate: AnyObject {
    func accountDidChange(_ account: Account)
}
