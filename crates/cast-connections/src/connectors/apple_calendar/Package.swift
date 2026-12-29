// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "LocalCalendar",
    platforms: [.macOS(.v14)],
    products: [.library(name: "LocalCalendar", targets: ["LocalCalendar"])],
    targets: [
        .target(name: "LocalCalendar"),
        .testTarget(name: "LocalCalendarTests", dependencies: ["LocalCalendar"]),
    ]
)
