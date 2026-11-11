import AppKit
import CoreGraphics
import CoreText
import Foundation

let side = 1024
let output = CommandLine.arguments.dropFirst().first ?? "assets/comic-viewer.png"
let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
guard let context = CGContext(
    data: nil,
    width: side,
    height: side,
    bitsPerComponent: 8,
    bytesPerRow: 0,
    space: colorSpace,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
) else {
    fatalError("Could not create icon drawing context")
}

func color(_ red: CGFloat, _ green: CGFloat, _ blue: CGFloat, _ alpha: CGFloat = 1) -> CGColor {
    NSColor(srgbRed: red, green: green, blue: blue, alpha: alpha).cgColor
}

func roundedRect(
    _ rect: CGRect,
    radius: CGFloat,
    fill: CGColor,
    stroke: CGColor? = nil,
    lineWidth: CGFloat = 1,
    in context: CGContext
) {
    let path = CGPath(
        roundedRect: rect,
        cornerWidth: radius,
        cornerHeight: radius,
        transform: nil
    )
    context.addPath(path)
    context.setFillColor(fill)
    if let stroke {
        context.setStrokeColor(stroke)
        context.setLineWidth(lineWidth)
        context.drawPath(using: .fillStroke)
    } else {
        context.fillPath()
    }
}

func drawText(
    _ text: String,
    at point: CGPoint,
    size: CGFloat,
    foreground: CGColor,
    in context: CGContext
) {
    let font = CTFontCreateWithName("HelveticaNeue-CondensedBlack" as CFString, size, nil)
    let attributes: [NSAttributedString.Key: Any] = [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): foreground,
    ]
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
    context.textPosition = point
    CTLineDraw(line, context)
}

func starburst(center: CGPoint, inner: CGFloat, outer: CGFloat, points: Int, in context: CGContext) {
    let path = CGMutablePath()
    for index in 0..<(points * 2) {
        let radius = index.isMultiple(of: 2) ? outer : inner
        let angle = CGFloat(index) * .pi / CGFloat(points) - .pi / 2
        let point = CGPoint(
            x: center.x + cos(angle) * radius,
            y: center.y + sin(angle) * radius
        )
        if index == 0 {
            path.move(to: point)
        } else {
            path.addLine(to: point)
        }
    }
    path.closeSubpath()
    context.addPath(path)
    context.setFillColor(color(1, 0.79, 0.28))
    context.setStrokeColor(color(0.08, 0.16, 0.18))
    context.setLineWidth(13)
    context.drawPath(using: .fillStroke)
}

let backgroundColors = [color(0.055, 0.20, 0.23), color(0.10, 0.39, 0.40)] as CFArray
let gradient = CGGradient(colorsSpace: colorSpace, colors: backgroundColors, locations: [0, 1])!
context.drawLinearGradient(
    gradient,
    start: CGPoint(x: 0, y: side),
    end: CGPoint(x: side, y: 0),
    options: []
)

context.setFillColor(color(0.45, 0.85, 0.77, 0.25))
for row in 0..<13 {
    for column in 0..<8 {
        let x = CGFloat(52 + column * 22)
        let y = CGFloat(90 + row * 22)
        context.fillEllipse(in: CGRect(x: x, y: y, width: 7, height: 7))
    }
}

context.saveGState()
context.translateBy(x: 512, y: 512)
context.rotate(by: -0.075)

roundedRect(
    CGRect(x: -270, y: -385, width: 610, height: 760),
    radius: 34,
    fill: color(0.98, 0.78, 0.31),
    stroke: color(0.06, 0.14, 0.16),
    lineWidth: 18,
    in: context
)
roundedRect(
    CGRect(x: -320, y: -355, width: 610, height: 760),
    radius: 34,
    fill: color(0.92, 0.31, 0.24),
    stroke: color(0.06, 0.14, 0.16),
    lineWidth: 20,
    in: context
)

context.setFillColor(color(0.06, 0.19, 0.21))
context.fill(CGRect(x: -320, y: -355, width: 58, height: 760))

roundedRect(
    CGRect(x: -235, y: 246, width: 445, height: 95),
    radius: 16,
    fill: color(1, 0.91, 0.71),
    in: context
)
drawText("COMIC", at: CGPoint(x: -204, y: 270), size: 67, foreground: color(0.07, 0.19, 0.21), in: context)

roundedRect(
    CGRect(x: -244, y: -82, width: 462, height: 293),
    radius: 12,
    fill: color(0.28, 0.65, 0.71),
    stroke: color(0.06, 0.14, 0.16),
    lineWidth: 13,
    in: context
)
starburst(center: CGPoint(x: 1, y: 70), inner: 86, outer: 151, points: 13, in: context)

let bolt = CGMutablePath()
bolt.move(to: CGPoint(x: 20, y: 178))
bolt.addLine(to: CGPoint(x: -61, y: 61))
bolt.addLine(to: CGPoint(x: -13, y: 61))
bolt.addLine(to: CGPoint(x: -41, y: -47))
bolt.addLine(to: CGPoint(x: 75, y: 96))
bolt.addLine(to: CGPoint(x: 18, y: 96))
bolt.closeSubpath()
context.addPath(bolt)
context.setFillColor(color(0.92, 0.31, 0.24))
context.setStrokeColor(color(0.06, 0.14, 0.16))
context.setLineWidth(12)
context.drawPath(using: .fillStroke)

context.setFillColor(color(1, 0.94, 0.77))
context.setStrokeColor(color(0.06, 0.14, 0.16))
context.setLineWidth(8)
context.fillEllipse(in: CGRect(x: 105, y: -47, width: 90, height: 66))
context.strokeEllipse(in: CGRect(x: 105, y: -47, width: 90, height: 66))
drawText("POW!", at: CGPoint(x: 116, y: -24), size: 20, foreground: color(0.06, 0.14, 0.16), in: context)

roundedRect(
    CGRect(x: -244, y: -298, width: 218, height: 174),
    radius: 10,
    fill: color(0.98, 0.78, 0.31),
    stroke: color(0.06, 0.14, 0.16),
    lineWidth: 12,
    in: context
)
roundedRect(
    CGRect(x: 2, y: -298, width: 216, height: 174),
    radius: 10,
    fill: color(0.86, 0.92, 0.83),
    stroke: color(0.06, 0.14, 0.16),
    lineWidth: 12,
    in: context
)
context.setFillColor(color(0.06, 0.14, 0.16))
context.fillEllipse(in: CGRect(x: -194, y: -224, width: 39, height: 39))
context.fillEllipse(in: CGRect(x: -78, y: -224, width: 39, height: 39))
context.fillEllipse(in: CGRect(x: 49, y: -224, width: 39, height: 39))
context.fillEllipse(in: CGRect(x: 131, y: -224, width: 39, height: 39))
drawText("ISSUE 01", at: CGPoint(x: -94, y: -341), size: 29, foreground: color(1, 0.91, 0.71), in: context)

context.restoreGState()

guard let image = context.makeImage() else {
    fatalError("Could not create icon image")
}
let bitmap = NSBitmapImageRep(cgImage: image)
guard let png = bitmap.representation(using: .png, properties: [:]) else {
    fatalError("Could not encode icon PNG")
}
try png.write(to: URL(fileURLWithPath: output))

func run(_ executable: String, _ arguments: [String]) throws {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: executable)
    process.arguments = arguments
    try process.run()
    process.waitUntilExit()
    guard process.terminationStatus == 0 else {
        throw NSError(domain: "IconGenerator", code: Int(process.terminationStatus))
    }
}

let iconsetPath = "assets/comic-viewer.iconset"
let iconsetURL = URL(fileURLWithPath: iconsetPath, isDirectory: true)
try FileManager.default.createDirectory(at: iconsetURL, withIntermediateDirectories: true)

let iconSizes: [(Int, String)] = [
    (16, "icon_16x16.png"),
    (32, "icon_16x16@2x.png"),
    (32, "icon_32x32.png"),
    (64, "icon_32x32@2x.png"),
    (128, "icon_128x128.png"),
    (256, "icon_128x128@2x.png"),
    (256, "icon_256x256.png"),
    (512, "icon_256x256@2x.png"),
    (512, "icon_512x512.png"),
    (1024, "icon_512x512@2x.png"),
]

for (size, filename) in iconSizes {
    try run("/usr/bin/sips", [
        "-z", "\(size)", "\(size)", output,
        "--out", iconsetURL.appendingPathComponent(filename).path,
    ])
}

let icnsPath = "assets/comic-viewer.icns"
try run("/usr/bin/iconutil", ["-c", "icns", iconsetPath, "-o", icnsPath])
try FileManager.default.removeItem(at: iconsetURL)
print("Wrote \(output) and \(icnsPath)")