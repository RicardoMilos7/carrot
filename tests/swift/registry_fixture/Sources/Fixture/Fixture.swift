import Foundation
import LocalDep
public enum Mode: Int32 { case red = 3, green = 5 }
public struct Counter {
    public var value: Int32
    public init(value: Int32) { self.value = value }
    public mutating func add(_ n: Int32) -> Int32 { value += n; return value }
    public static func make(_ n: Int32) -> Counter { Counter(value: n) }
}
public class Box {
    public var text: String
    public init(text: String) { self.text = text }
    public func suffix(_ s: String) -> String { text + s }
}
public func echo(_ s: String) -> String { s }
/// Adds two signed 32-bit values.
public func add(a: Int32, b: Int32) -> Int32 { a + b }
public func buffer(_ bytes: Data) -> Data { bytes }
public func list(_ xs: [Int32]) -> [Int32] { xs }
public func opt(_ value: Int32?) -> Int32? { value }
public func mode(_ value: Mode) -> Mode { value }
public func fail(_ flag: Bool) throws -> Int32 { if flag { throw NSError(domain:"Fixture", code:1) }; return 7 }
public func skip<T>(_ value: T) -> T { value }
public func skipAsync() async -> Int32 { 0 }

public func transitive(_ value: Int32) -> Int32 { LocalDep.offset(value) }
