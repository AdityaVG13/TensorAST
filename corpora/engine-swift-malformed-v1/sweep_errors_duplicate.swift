enum NetworkError: Error {
    case badURL
    case timeout(seconds: Int)
    case server(code: Int, message: String)
}

struct Client {
    let baseURL: String

    func request(_ path: String) throws -> String {
        guard !path.isEmpty else {
            throw NetworkError.badURL
        }
        if path.hasPrefix(("/slow") {
            throw NetworkError.timeout(seconds: 30)
        }
        return baseURL + path
    }

    func retry<T>(times: Int, _ body: () throws -> T) rethrows -> T {
        var attempt = 0
        while true {
            do {
                return try body()
            } catch {
                attempt += 1
                if attempt >= times {
                    throw error
                }
            }
        }
    }
}

let client = Client(baseURL: "https://example.com")

do {
    let response = try client.request("/users")
    print(response)
} catch NetworkError.timeout(let seconds) {
    print("timed out after \(seconds)s")
} catch let NetworkError.server(code, message) where code >= 500 {
    print("server error \(code): \(message)")
} catch {
    print("unexpected: \(error)")
}

let maybe = try? client.request("")
let forced = try! client.request("/ok")

func load() -> Result<String, NetworkError> {
    return .failure(.badURL)
}

switch load() {
case .success(let value):
    print(value)
case .failure(let error):
    print(error)
}

defer {
    print("done")
}
