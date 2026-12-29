// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "LocalReminders",
    platforms: [.macOS(.v14)],
    products: [.library(name: "LocalReminders", targets: ["LocalReminders"])],
    targets: [
        .target(name: "LocalReminders"),
        .testTarget(name: "LocalRemindersTests", dependencies: ["LocalReminders"]),
    ]
)
