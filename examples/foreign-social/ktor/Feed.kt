import carrot.kotlin.Runner
import io.ktor.http.ContentType
import io.ktor.http.HttpStatusCode
import io.ktor.server.application.call
import io.ktor.server.cio.CIO
import io.ktor.server.engine.embeddedServer
import io.ktor.server.request.receiveChannel
import io.ktor.server.response.respondText
import io.ktor.server.routing.get
import io.ktor.server.routing.post
import io.ktor.server.routing.routing
import io.ktor.utils.io.readAvailable
import java.nio.ByteBuffer
import java.nio.file.Path
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

@Serializable
private data class NewPost(val author: String, val body: String)

fun main(args: Array<String>) {
    require(args.size == 2) { "expected the Carrot runner path and a loopback port" }
    val port = args[1].toInt()
    require(port in 1..65535)
    val exports = CarrotExports(Runner(Path.of(args[0]).toAbsolutePath(), timeoutMillis = 5_000))
    val posts = mutableListOf<CarrotExports.Dto_Post>()
    val lock = Any()
    val json = Json { ignoreUnknownKeys = false }
    embeddedServer(CIO, host = "127.0.0.1", port = port) {
        routing {
            get("/health") { call.respondText("ok") }
            get("/posts") {
                val snapshot = synchronized(lock) { posts.toList() }
                call.respondText(json.encodeToString(snapshot), ContentType.Application.Json)
            }
            post("/posts") {
                // Buffer at most one byte more than the limit; this also handles chunked bodies.
                val input = call.receiveChannel()
                val raw = ByteArray(4097)
                var end = 0
                while (end < raw.size) {
                    val count = input.readAvailable(raw, end, raw.size - end)
                    if (count < 0) break
                    end += count
                }
                if (end == raw.size) {
                    call.respondText("request too large", status = HttpStatusCode.PayloadTooLarge)
                    return@post
                }
                val request = try {
                    val text = Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(raw, 0, end)).toString()
                    json.decodeFromString<NewPost>(text)
                } catch (_: java.nio.charset.CharacterCodingException) {
                    call.respondText("invalid UTF-8", status = HttpStatusCode.BadRequest)
                    return@post
                } catch (_: kotlinx.serialization.SerializationException) {
                    call.respondText("invalid JSON", status = HttpStatusCode.BadRequest)
                    return@post
                }
                // The generated runner uses files/process waits; don't block a CIO event-loop thread.
                val result = withContext(Dispatchers.IO) { exports.make_post(request.author, request.body) }
                if (result == null) {
                    call.respondText("invalid post", status = HttpStatusCode.BadRequest)
                    return@post
                }
                val inserted = synchronized(lock) {
                    if (posts.size >= 128) false else posts.add(result)
                }
                if (!inserted) {
                    call.respondText("feed is full", status = HttpStatusCode.Conflict)
                    return@post
                }
                call.respondText(json.encodeToString(result), ContentType.Application.Json, HttpStatusCode.Created)
            }
        }
    }.start(wait = true)
}
