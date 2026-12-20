#!/usr/bin/env swift
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

// Coucou "Jouet Tactile" App Icon Generator
// Follows Helvet export rules (`~/Dev/helvet/docs/ICONOGRAPHY.md`):
// - iOS: Full-bleed OPAQUE 1024x1024 RGB PNG (zero transparency, zero white border!)
// - macOS: Centered 824/1024 squircle with transparent margin & drop shadow across all 10 HIG sizes.

let repoRoot = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let iosAssetsDir = repoRoot.appendingPathComponent("companion/ios/Sources/Assets.xcassets", isDirectory: true)
let macAssetsDir = repoRoot.appendingPathComponent("simulator/macos/Sources/Assets.xcassets", isDirectory: true)
let iosIconDir = iosAssetsDir.appendingPathComponent("AppIcon.appiconset", isDirectory: true)
let macIconDir = macAssetsDir.appendingPathComponent("AppIcon.appiconset", isDirectory: true)

let fm = FileManager.default
try fm.createDirectory(at: iosIconDir, withIntermediateDirectories: true)
try fm.createDirectory(at: macIconDir, withIntermediateDirectories: true)

let talkRed = CGColor(srgbRed: 0.851, green: 0.220, blue: 0.161, alpha: 1.0)     // #D93829
let listenGreen = CGColor(srgbRed: 0.102, green: 0.498, blue: 0.275, alpha: 1.0) // #1A7F46
let warmCharcoal = CGColor(srgbRed: 0.114, green: 0.106, blue: 0.094, alpha: 1.0)

let ledPalette: [CGColor] = [
    CGColor(srgbRed: 0.851, green: 0.220, blue: 0.161, alpha: 1.0), // Coquelicot
    CGColor(srgbRed: 0.851, green: 0.420, blue: 0.086, alpha: 1.0), // Mandarine
    CGColor(srgbRed: 0.840, green: 0.620, blue: 0.050, alpha: 1.0), // Tournesol
    CGColor(srgbRed: 0.102, green: 0.498, blue: 0.275, alpha: 1.0), // Prairie
    CGColor(srgbRed: 0.055, green: 0.486, blue: 0.525, alpha: 1.0), // Lagon
    CGColor(srgbRed: 0.118, green: 0.400, blue: 0.722, alpha: 1.0), // Ciel
    CGColor(srgbRed: 0.431, green: 0.267, blue: 0.769, alpha: 1.0), // Lavande
    CGColor(srgbRed: 0.761, green: 0.169, blue: 0.471, alpha: 1.0), // Framboise
]

func makeBitmapContext(size: Int, opaque: Bool) -> CGContext {
    let cs = CGColorSpace(name: CGColorSpace.sRGB)!
    let alphaInfo: CGImageAlphaInfo = opaque ? .noneSkipLast : .premultipliedLast
    let ctx = CGContext(
        data: nil,
        width: size,
        height: size,
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: cs,
        bitmapInfo: alphaInfo.rawValue
    )!
    ctx.interpolationQuality = .high
    ctx.setAllowsAntialiasing(true)
    ctx.setShouldAntialias(true)
    return ctx
}

func writePNG(_ ctx: CGContext, to url: URL) throws {
    guard let img = ctx.makeImage(),
          let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
        fatalError("Failed to create PNG at \(url.path)")
    }
    CGImageDestinationAddImage(dest, img, nil)
    guard CGImageDestinationFinalize(dest) else {
        fatalError("Failed to finalize PNG at \(url.path)")
    }
}

func drawTactileCreamBackground(in ctx: CGContext, rect: CGRect) {
    let cs = CGColorSpace(name: CGColorSpace.sRGB)!
    let colors = [
        CGColor(srgbRed: 0.996, green: 0.990, blue: 0.976, alpha: 1.0), // Warm top chalk
        CGColor(srgbRed: 0.968, green: 0.953, blue: 0.922, alpha: 1.0), // Cream mid
        CGColor(srgbRed: 0.929, green: 0.906, blue: 0.859, alpha: 1.0), // Soft warm stone base
    ] as CFArray
    let grad = CGGradient(colorsSpace: cs, colors: colors, locations: [0.0, 0.55, 1.0])!
    ctx.drawLinearGradient(
        grad,
        start: CGPoint(x: rect.midX, y: rect.maxY),
        end: CGPoint(x: rect.midX, y: rect.minY),
        options: []
    )
}

func drawCoucouGlyph(in ctx: CGContext, center: CGPoint, plateSize s: CGFloat, withDepth: Bool) {
    // 1. Subtle recessed console plate circle
    let ringRadius = s * 0.355
    let diskRadius = s * 0.275
    ctx.saveGState()
    ctx.setFillColor(CGColor(srgbRed: 1.0, green: 1.0, blue: 1.0, alpha: 0.72))
    ctx.fillEllipse(in: CGRect(x: center.x - diskRadius, y: center.y - diskRadius, width: diskRadius * 2, height: diskRadius * 2))
    ctx.setStrokeColor(CGColor(srgbRed: 0.85, green: 0.81, blue: 0.74, alpha: 0.9))
    ctx.setLineWidth(max(1.0, s * 0.008))
    ctx.strokeEllipse(in: CGRect(x: center.x - diskRadius, y: center.y - diskRadius, width: diskRadius * 2, height: diskRadius * 2))
    ctx.restoreGState()

    // 2. 12-dot joyful WS2812B LED halo
    let dotDiameter = s * 0.068
    for i in 0..<12 {
        let angle = (CGFloat(i) * (.pi * 2.0 / 12.0)) + (.pi / 2.0)
        let dx = cos(angle) * ringRadius
        let dy = sin(angle) * ringRadius
        let dotRect = CGRect(
            x: center.x + dx - dotDiameter / 2,
            y: center.y + dy - dotDiameter / 2,
            width: dotDiameter,
            height: dotDiameter
        )
        ctx.saveGState()
        if withDepth {
            ctx.setShadow(
                offset: CGSize(width: 0, height: -s * 0.006),
                blur: s * 0.015,
                color: CGColor(srgbRed: 0.11, green: 0.10, blue: 0.09, alpha: 0.16)
            )
        }
        ctx.setFillColor(ledPalette[i % ledPalette.count])
        ctx.fillEllipse(in: dotRect)
        ctx.restoreGState()
    }

    // 3. Twin tactile arcade buttons (Rouge Parler + Vert Écouter)
    let btnDiameter = s * 0.195
    let offset = s * 0.125
    let buttons: [(CGFloat, CGColor)] = [(-offset, talkRed), (offset, listenGreen)]

    for (xOffset, fillColor) in buttons {
        let btnRect = CGRect(
            x: center.x + xOffset - btnDiameter / 2,
            y: center.y - btnDiameter / 2,
            width: btnDiameter,
            height: btnDiameter
        )
        ctx.saveGState()
        if withDepth {
            ctx.setShadow(
                offset: CGSize(width: 0, height: -s * 0.018),
                blur: s * 0.035,
                color: CGColor(srgbRed: 0.11, green: 0.10, blue: 0.09, alpha: 0.28)
            )
        }
        ctx.setFillColor(fillColor)
        ctx.fillEllipse(in: btnRect)
        ctx.restoreGState()

        // Specular top bevel highlight
        let inner = btnRect.insetBy(dx: btnDiameter * 0.12, dy: btnDiameter * 0.12)
        ctx.saveGState()
        ctx.setStrokeColor(CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.28))
        ctx.setLineWidth(max(1.0, s * 0.008))
        ctx.strokeEllipse(in: inner)
        ctx.restoreGState()
    }
}

func renderIOSIcon(size px: Int) -> CGContext {
    let ctx = makeBitmapContext(size: px, opaque: true)
    let s = CGFloat(px)
    drawTactileCreamBackground(in: ctx, rect: CGRect(x: 0, y: 0, width: s, height: s))
    drawCoucouGlyph(in: ctx, center: CGPoint(x: s / 2, y: s / 2), plateSize: s, withDepth: px >= 64)
    return ctx
}

func renderMacIcon(size px: Int) -> CGContext {
    let ctx = makeBitmapContext(size: px, opaque: false)
    let s = CGFloat(px)
    let plateSize = s * (824.0 / 1024.0)
    let origin = (s - plateSize) / 2.0
    let plateRect = CGRect(x: origin, y: origin, width: plateSize, height: plateSize)
    let cornerR = plateSize * 0.225
    let platePath = CGPath(roundedRect: plateRect, cornerWidth: cornerR, cornerHeight: cornerR, transform: nil)

    // Drop shadow behind padded squircle
    ctx.saveGState()
    ctx.setShadow(
        offset: CGSize(width: 0, height: -s * 0.014),
        blur: s * 0.032,
        color: CGColor(srgbRed: 0.11, green: 0.10, blue: 0.09, alpha: 0.26)
    )
    ctx.setFillColor(warmCharcoal)
    ctx.addPath(platePath)
    ctx.fillPath()
    ctx.restoreGState()

    ctx.saveGState()
    ctx.addPath(platePath)
    ctx.clip()
    drawTactileCreamBackground(in: ctx, rect: plateRect)
    ctx.setStrokeColor(CGColor(srgbRed: 0.85, green: 0.81, blue: 0.74, alpha: 1.0))
    ctx.setLineWidth(max(1.0, s * 0.004))
    ctx.addPath(platePath)
    ctx.strokePath()
    ctx.restoreGState()

    drawCoucouGlyph(in: ctx, center: CGPoint(x: s / 2, y: s / 2), plateSize: plateSize, withDepth: px >= 64)
    return ctx
}

// 1. Write iOS full-bleed opaque 1024x1024 AppIcon
try writePNG(renderIOSIcon(size: 1024), to: iosIconDir.appendingPathComponent("AppIcon-1024.png"))
let iosContents = """
{
  "images" : [
    {
      "filename" : "AppIcon-1024.png",
      "idiom" : "universal",
      "platform" : "ios",
      "size" : "1024x1024"
    }
  ],
  "info" : { "author" : "xcode", "version" : 1 }
}
"""
try iosContents.write(to: iosIconDir.appendingPathComponent("Contents.json"), atomically: true, encoding: .utf8)
try """
{ "info" : { "author" : "xcode", "version" : 1 } }
""".write(to: iosAssetsDir.appendingPathComponent("Contents.json"), atomically: true, encoding: .utf8)

// 2. Write macOS 10-size HIG AppIcon
let macSpecs: [(pt: Int, scale: Int, px: Int)] = [
    (16, 1, 16), (16, 2, 32),
    (32, 1, 32), (32, 2, 64),
    (128, 1, 128), (128, 2, 256),
    (256, 1, 256), (256, 2, 512),
    (512, 1, 512), (512, 2, 1024),
]
var macEntries: [String] = []
for spec in macSpecs {
    let fname = "AppIcon-\(spec.pt)x\(spec.pt)@\(spec.scale)x.png"
    try writePNG(renderMacIcon(size: spec.px), to: macIconDir.appendingPathComponent(fname))
    macEntries.append("""
        { "filename" : "\(fname)", "idiom" : "mac", "scale" : "\(spec.scale)x", "size" : "\(spec.pt)x\(spec.pt)" }
    """)
}
let macContents = """
{
  "images" : [
\(macEntries.joined(separator: ",\n"))
  ],
  "info" : { "author" : "xcode", "version" : 1 }
}
"""
try macContents.write(to: macIconDir.appendingPathComponent("Contents.json"), atomically: true, encoding: .utf8)
try """
{ "info" : { "author" : "xcode", "version" : 1 } }
""".write(to: macAssetsDir.appendingPathComponent("Contents.json"), atomically: true, encoding: .utf8)

print("Generated Coucou iOS (1024x1024 opaque RGB) & macOS (10 HIG sizes) AppIcons!")
