// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "VleerKit",
    platforms: [.iOS("26.1")],
    products: [
        .library(name: "VleerKit", targets: ["VleerKit"]),
    ],
    targets: [
        .binaryTarget(name: "VleerFFI", path: "Frameworks/VleerFFI.xcframework"),
        .target(
            name: "VleerKit",
            dependencies: ["VleerFFI"],
            linkerSettings: [
                .linkedFramework("AVFAudio"),
                .linkedFramework("AudioToolbox"),
                .linkedFramework("CoreAudio"),
                .linkedFramework("Foundation"),
                .linkedFramework("CoreFoundation"),
                .linkedLibrary("iconv"),
                .linkedLibrary("c++"),
                .linkedLibrary("z"),
            ]
        ),
    ],
    swiftLanguageModes: [.v5]
)
