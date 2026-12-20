// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "CarrotSocialFeed",
    platforms: [.macOS(.v14)],
    dependencies: [
        .package(url: "https://github.com/hummingbird-project/hummingbird.git", exact: "2.17.0")
    ],
    targets: [
        .executableTarget(name: "Feed", dependencies: [
            .product(name: "Hummingbird", package: "hummingbird")
        ])
    ]
)
