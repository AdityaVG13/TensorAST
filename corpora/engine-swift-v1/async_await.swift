import Foundation

actor Cache {
    private var storage: [String: Data] = [:]

    func value(for key: String) -> Data? {
        storage[key]
    }

    func insert(_ data: Data, for key: String) {
        storage[key] = data
    }
}

struct ImageLoader {
    let cache = Cache()
    let session: URLSession

    func load(_ url: URL) async throws -> Data {
        if let cached = await cache.value(for: url.absoluteString) {
            return cached
        }
        let (data, response) = try await session.data(from: url)
        guard let http = response as? HTTPURLResponse,
              http.statusCode == 200
        else {
            throw URLError(.badServerResponse)
        }
        await cache.insert(data, for: url.absoluteString)
        return data
    }

    func loadAll(_ urls: [URL]) async -> [Data] {
        await withTaskGroup(of: Data?.self) { group in
            for url in urls {
                group.addTask {
                    try? await self.load(url)
                }
            }
            var results: [Data] = []
            for await item in group {
                if let item = item {
                    results.append(item)
                }
            }
            return results
        }
    }
}

@MainActor
final class ViewModel: ObservableObject {
    @Published var items: [String] = []
    @Published private(set) var isLoading = false

    func refresh() {
        Task {
            isLoading = true
            defer { isLoading = false }
            async let first = fetchNames()
            async let second = fetchNames()
            items = await first + second
        }
    }

    nonisolated func fetchNames() async -> [String] {
        try? await Task.sleep(nanoseconds: 1_000_000)
        return ["a", "b"]
    }
}
