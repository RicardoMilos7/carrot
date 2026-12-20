import Foundation
import Hummingbird

struct NewPost: Decodable, Sendable {
    let author: String
    let body: String
}

actor Feed {
    private let exports: CarrotExports
    private var posts: [CarrotExports.Dto_Post] = []

    init(path: String) throws {
        exports = try CarrotExports(executable: URL(fileURLWithPath: path))
    }

    func list() throws -> Data { try JSONEncoder().encode(posts) }

    func add(_ request: NewPost) throws -> Data {
        guard posts.count < 128 else { throw HTTPError(.conflict) }
        guard let post = try exports.make_post(author: request.author, body: request.body) else {
            throw HTTPError(.badRequest)
        }
        posts.append(post)
        return try JSONEncoder().encode(post)
    }
}

let arguments = CommandLine.arguments
guard arguments.count == 3, let port = Int(arguments[2]), (1...65535).contains(port) else {
    fatalError("Expected the Carrot runner path and a loopback port")
}
let feed = try Feed(path: arguments[1])
let router = Router()
router.get("health") { _, _ in "ok" }
router.get("posts") { _, _ in
    Response(
        status: .ok, headers: [.contentType: "application/json"],
        body: .init(byteBuffer: .init(bytes: try await feed.list()))
    )
}
router.post("posts") { request, context in
    let input = try await request.decode(as: NewPost.self, context: context)
    let body = try await feed.add(input)
    return Response(
        status: .created, headers: [.contentType: "application/json"],
        body: .init(byteBuffer: .init(bytes: body))
    )
}
try await Application(router: router, configuration: .init(address: .hostname("127.0.0.1", port: port))).runService()
