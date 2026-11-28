// アプリアイコンを生成する: リキッドグラス風の「見開きのガラス」。
// リポジトリのルートで実行する: swift assets/generate-icon.swift [出力 PNG]
// assets/flippy-viewer.png（1024px）と assets/flippy-viewer.icns を書き出す。
import AppKit
import CoreGraphics
import Foundation

let side = 1024
let output = CommandLine.arguments.dropFirst().first ?? "assets/flippy-viewer.png"
let cs = CGColorSpace(name: CGColorSpace.sRGB)!

func rgb(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, _ a: CGFloat = 1) -> CGColor {
    CGColor(colorSpace: cs, components: [r, g, b, a])!
}
func hex(_ v: UInt32, _ a: CGFloat = 1) -> CGColor {
    rgb(CGFloat((v >> 16) & 0xff) / 255, CGFloat((v >> 8) & 0xff) / 255, CGFloat(v & 0xff) / 255, a)
}
func gradient(_ colors: [CGColor], _ locations: [CGFloat]? = nil) -> CGGradient {
    CGGradient(colorsSpace: cs, colors: colors as CFArray, locations: locations)!
}
func rounded(_ r: CGRect, _ radius: CGFloat) -> CGPath {
    CGPath(roundedRect: r, cornerWidth: radius, cornerHeight: radius, transform: nil)
}

// macOS のアイコングリッド: 1024 中 824 の角丸正方形（余白は影のため）。
let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
let tilePath = rounded(tile, 185)

/// 背景タイル: グラデーション + ぼんやりした色の光 + 縁のハイライト。
func drawTile(_ c: CGContext, top: CGColor, bottom: CGColor, glows: [(CGPoint, CGFloat, CGColor)]) {
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -18), blur: 40, color: rgb(0, 0, 0, 0.35))
    c.addPath(tilePath); c.setFillColor(bottom); c.fillPath()
    c.restoreGState()

    c.saveGState()
    c.addPath(tilePath); c.clip()
    c.drawLinearGradient(gradient([top, bottom]), start: CGPoint(x: 0, y: tile.maxY),
                         end: CGPoint(x: 0, y: tile.minY), options: [])
    for (p, r, col) in glows {
        c.drawRadialGradient(gradient([col, col.copy(alpha: 0)!]), startCenter: p, startRadius: 0,
                             endCenter: p, endRadius: r, options: [])
    }
    c.restoreGState()
    rimLight(c, tilePath, width: 6, strength: 0.55)
}

/// 縁の光（左上が明るく右下へ消える）。リキッドグラスの「縁で光が屈折する」感じ。
func rimLight(_ c: CGContext, _ path: CGPath, width: CGFloat, strength: CGFloat) {
    let box = path.boundingBox
    c.saveGState()
    c.addPath(path); c.clip()
    c.addPath(path); c.setLineWidth(width * 2); c.replacePathWithStrokedPath(); c.clip()
    c.drawLinearGradient(
        gradient([rgb(1, 1, 1, strength), rgb(1, 1, 1, strength * 0.08), rgb(1, 1, 1, strength * 0.45)],
                 [0, 0.55, 1]),
        start: CGPoint(x: box.minX, y: box.maxY), end: CGPoint(x: box.maxX, y: box.minY), options: [])
    c.restoreGState()
}

/// ガラスの板: 影 → 半透明の白（上ほど明るい）→ 色味 → 上部の映り込み → 縁の光。
func glass(_ c: CGContext, _ path: CGPath, tint: CGColor, tintAlpha: CGFloat = 0.22,
           shadow: CGFloat = 0.28, highlight: CGFloat = 0.35) {
    let box = path.boundingBox
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -box.height * 0.04), blur: box.height * 0.08,
                color: rgb(0, 0, 0, shadow))
    c.addPath(path); c.setFillColor(tint.copy(alpha: tintAlpha)!); c.fillPath()
    c.restoreGState()

    c.saveGState()
    c.addPath(path); c.clip()
    c.drawLinearGradient(gradient([rgb(1, 1, 1, 0.42), rgb(1, 1, 1, 0.10), rgb(1, 1, 1, 0.18)], [0, 0.6, 1]),
                         start: CGPoint(x: box.minX, y: box.maxY), end: CGPoint(x: box.maxX, y: box.minY),
                         options: [])
    // 上部の柔らかい映り込み
    let hl = CGPoint(x: box.minX + box.width * 0.3, y: box.maxY)
    c.drawRadialGradient(gradient([rgb(1, 1, 1, highlight), rgb(1, 1, 1, 0)]), startCenter: hl,
                         startRadius: 0, endCenter: hl, endRadius: box.width * 0.75, options: [])
    // 下端の内側の陰（厚みを出す）
    c.drawLinearGradient(gradient([rgb(0, 0, 0, 0), rgb(0, 0, 0, 0.10)]),
                         start: CGPoint(x: 0, y: box.minY + box.height * 0.25),
                         end: CGPoint(x: 0, y: box.minY), options: [])
    c.restoreGState()
    rimLight(c, path, width: max(3, box.width * 0.008), strength: 0.95)
}

// ---- 見開きのガラス（コマ割りの入ったページ 2 枚）
func iconA(_ c: CGContext) {
    drawTile(c, top: hex(0x3FD0C9), bottom: hex(0x1D5FA8), glows: [
        (CGPoint(x: 260, y: 820), 420, hex(0x9BF5E4, 0.55)),
        (CGPoint(x: 820, y: 220), 380, hex(0x6A5CFF, 0.45)),
    ])
    // ページ 2 枚はアイコンの中心付近を基準に拡大する（小さすぎると本体の余白ばかり目立つ）
    let pageScale: CGFloat = 1.35
    c.saveGState()
    c.translateBy(x: 512, y: 500)
    c.scaleBy(x: pageScale, y: pageScale)
    c.translateBy(x: -512, y: -500)
    // 左右のページ（中央で少し重なり、外側へ開く）
    let w: CGFloat = 270, h: CGFloat = 400
    for (dx, angle, tint) in [(-1.0, 0.09, hex(0xFFFFFF)), (1.0, -0.09, hex(0xCFF7FF))] as [(CGFloat, CGFloat, CGColor)] {
        c.saveGState()
        c.translateBy(x: 512 + dx * 128, y: 500)
        c.rotate(by: angle)
        let p = rounded(CGRect(x: -w / 2, y: -h / 2, width: w, height: h), 46)
        glass(c, p, tint: tint, tintAlpha: 0.20)
        // コマ割り（ごく控えめ）。左右で割り方を変え、見開き全体で点対称に近い配置にする:
        // 左ページ = 上に横長 1 コマ + 下に 2 コマ、右ページ = 上に大小 2 コマ + 下に横長 1 コマ。
        let left = -w / 2 + 40, inner = w - 80, gap: CGFloat = 16
        let top: CGFloat = 150, bottom: CGFloat = -150
        c.setFillColor(rgb(1, 1, 1, 0.55))
        if dx < 0 {
            c.addPath(rounded(CGRect(x: left, y: 30, width: inner, height: top - 30), 18))
            let half = (inner - gap) / 2
            c.addPath(rounded(CGRect(x: left, y: bottom, width: half, height: 150), 18))
            c.addPath(rounded(CGRect(x: left + half + gap, y: bottom, width: half, height: 150), 18))
        } else {
            let narrow = (inner - gap) * 0.4
            c.addPath(rounded(CGRect(x: left, y: 0, width: narrow, height: top), 18))
            c.addPath(rounded(CGRect(x: left + narrow + gap, y: 0, width: inner - narrow - gap, height: top), 18))
            c.addPath(rounded(CGRect(x: left, y: bottom, width: inner, height: 120), 18))
        }
        c.fillPath()
        c.restoreGState()
    }
    c.restoreGState()
}

guard let context = CGContext(
    data: nil,
    width: side,
    height: side,
    bitsPerComponent: 8,
    bytesPerRow: 0,
    space: cs,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
) else {
    fatalError("Could not create icon drawing context")
}
iconA(context)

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

let iconsetPath = "assets/flippy-viewer.iconset"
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

let icnsPath = "assets/flippy-viewer.icns"
try run("/usr/bin/iconutil", ["-c", "icns", iconsetPath, "-o", icnsPath])
try FileManager.default.removeItem(at: iconsetURL)
print("Wrote \(output) and \(icnsPath)")