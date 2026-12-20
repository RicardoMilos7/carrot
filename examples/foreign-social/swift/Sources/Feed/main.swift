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

    func list() -> [CarrotExports.Dto_Post] { posts }

    func add(_ request: NewPost) throws -> CarrotExports.Dto_Post {
        guard posts.count < 128 else { throw HTTPError(.conflict) }
        guard let post = try exports.make_post(author: request.author, body: request.body) else {
            throw HTTPError(.badRequest)
        }
        posts.append(post)
        return post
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
        body: .init(byteBuffer: .init(bytes: try await JSONEncoder().encode(feed.list())))
    )
}
router.post("posts") { request, context in
    let input = try await request.decode(as: NewPost.self, context: context)
    let post = try await feed.add(input)
    return Response(
        status: .created, headers: [.contentType: "application/json"],
        body: .init(byteBuffer: .init(bytes: try JSONEncoder().encode(post)))
    )
}
try await Application(router: router, configuration: .init(address: .hostname("127.0.0.1", port: port))).runService()
