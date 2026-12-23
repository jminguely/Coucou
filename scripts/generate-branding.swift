#!/usr/bin/env swift
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

// Coucou (Helvet Studio) Icon & BrandMark Generator
// Follows `~/Dev/helvet/docs/ICONOGRAPHY.md` & `~/Dev/helvet/templates/generate-icon.swift`:
// - Anodized obsidian-graphite studio casing (#2F3238 -> #1B1C21 -> #111216) + top studio glow
// - Swiss Ivory (#F8F7F4) minimalist cuckoo-clock / birdhouse silhouette
// - Single Precision Accent: Rouge Parler / Coquelicot (#F2573D) center dot
//
// Generates:
// 1. iOS AppIcon.appiconset (full-bleed OPAQUE 1024x1024 RGB — zero white border!)
// 2. macOS Simulator AppIcon.appiconset (all 10 HIG sizes, 824/1024 padded squircle + shadow + rim)
// 3. BrandMark.imageset (monochrome template glyph @1x/@2x/@3x)
//
// Run from repo root:
//   swift scripts/generate-branding.swift

let fm = FileManager.default
let repoRoot = URL(fileURLWithPath: fm.currentDirectoryPath)
let iosAssetsDir = repoRoot.appendingPathComponent("companion/ios/Sources/Assets.xcassets", isDirectory: true)
let macAssetsDir = repoRoot.appendingPathComponent("simulator/macos/Sources/Assets.xcassets", isDirectory: true)
let iosIconDir = iosAssetsDir.appendingPathComponent("AppIcon.appiconset", isDirectory: true)
let macIconDir = macAssetsDir.appendingPathComponent("AppIcon.appiconset", isDirectory: true)
let brandMarkDir = iosAssetsDir.appendingPathComponent("BrandMark.imageset", isDirectory: true)

// Coucou Precision Accent: Rouge Parler / Coquelicot (#F2573D)
let coucouAccent = CGColor(srgbRed: 0.949, green: 0.341, blue: 0.239, alpha: 1.0)
let swissIvory = CGColor(srgbRed: 0.972, green: 0.968, blue: 0.955, alpha: 1.0)
let templateBlack = CGColor(srgbRed: 0.0, green: 0.0, blue: 0.0, alpha: 1.0)

func resetDir(_ url: URL) throws {
    if fm.fileExists(atPath: url.path) {
        try fm.removeItem(at: url)
    }
    try fm.createDirectory(at: url, withIntermediateDirectories: true)
}

func makeBitmapContext(size: Int, opaque: Bool = false) -> CGContext {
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

func writeJSON(_ text: String, to url: URL) throws {
    try text.data(using: .utf8)!.write(to: url, options: .atomic)
}

func drawObsidianBackground(in ctx: CGContext, rect: CGRect) {
    let cs = CGColorSpace(name: CGColorSpace.sRGB)!
    let bgColors = [
        CGColor(srgbRed: 0.185, green: 0.195, blue: 0.220, alpha: 1.0), // Top graphite sheen (#2F3238)
        CGColor(srgbRed: 0.105, green: 0.112, blue: 0.128, alpha: 1.0), // Mid obsidian (#1B1C21)
        CGColor(srgbRed: 0.068, green: 0.072, blue: 0.085, alpha: 1.0), // Deep base (#111216)
    ] as CFArray
    let bgGrad = CGGradient(colorsSpace: cs, colors: bgColors, locations: [0.0, 0.52, 1.0])!
    ctx.drawLinearGradient(
        bgGrad,
        start: CGPoint(x: rect.midX, y: rect.maxY),
        end: CGPoint(x: rect.midX, y: rect.minY),
        options: []
    )

    let glowColors = [
        CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.095),
        CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.0),
    ] as CFArray
    let glowGrad = CGGradient(colorsSpace: cs, colors: glowColors, locations: [0.0, 1.0])!
    ctx.drawRadialGradient(
        glowGrad,
        startCenter: CGPoint(x: rect.midX, y: rect.maxY * 0.96),
        startRadius: 0,
        endCenter: CGPoint(x: rect.midX, y: rect.maxY * 0.72),
        endRadius: rect.width * 0.68,
        options: []
    )
}

/// Coucou Cuckoo-Clock / Birdhouse Mark.
/// Faithful to the minimalist geometric silhouette:
/// - Pitched roof with smooth rounded apex and overhanging rounded eaves
/// - Rounded U-shaped birdhouse walls descending beneath the eaves
/// - Short centered vertical pendulum/post at the bottom
/// - Single centered circular accent dot (Rouge Parler / Coquelicot #F2573D)
///
/// Coordinate space: CoreGraphics bottom-left origin (+Y is up).
func drawCoucouGlyph(
    in ctx: CGContext,
    center: CGPoint,
    height h: CGFloat,
    primaryColor: CGColor,
    accentColor: CGColor,
    withSubtleDepth: Bool
) {
    func pt(_ u: CGFloat, _ v: CGFloat) -> CGPoint {
        CGPoint(x: center.x + u * h, y: center.y + v * h)
    }

    let strokeWidth = h * 0.128

    // Roof geometry (pitched chevron with gently rounded crown & overhanging eaves)
    let leftEave = pt(-0.435, 0.115)
    let rightEave = pt(0.435, 0.115)
    let apexVertex = pt(0.0, 0.445)
    let apexRadius = h * 0.115

    // House walls meet the roof slope cleanly inside the eaves
    let wallX: CGFloat = 0.295
    let roofSlopeAtWall: CGFloat = 0.445 - (wallX / 0.435) * (0.445 - 0.115)
    let baseY: CGFloat = -0.250
    let cornerRadius = h * 0.155

    // Short centered bottom pendulum / post
    let pendulumTop = pt(0.0, baseY)
    let pendulumBottom = pt(0.0, -0.435)

    // Central cuckoo dot
    let dotCenter = pt(0.0, 0.030)
    let dotRadius = h * 0.078

    // 1. Primary Swiss Ivory (or Template Black) cuckoo-clock house & pendulum
    ctx.saveGState()
    if withSubtleDepth {
        ctx.setShadow(
            offset: CGSize(width: 0, height: -h * 0.022),
            blur: h * 0.045,
            color: CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 0.42)
        )
    }

    ctx.setStrokeColor(primaryColor)
    ctx.setLineWidth(strokeWidth)
    ctx.setLineCap(.round)
    ctx.setLineJoin(.round)

    // Combine all primary strokes in a single transparency layer so drop shadow is uniform
    ctx.beginTransparencyLayer(auxiliaryInfo: nil)

    // Pitched roof
    ctx.beginPath()
    ctx.move(to: leftEave)
    ctx.addArc(tangent1End: apexVertex, tangent2End: rightEave, radius: apexRadius)
    ctx.addLine(to: rightEave)
    ctx.strokePath()

    // Rounded house walls (U-body)
    ctx.beginPath()
    ctx.move(to: pt(-wallX, roofSlopeAtWall))
    ctx.addArc(
        tangent1End: pt(-wallX, baseY),
        tangent2End: pt(0.0, baseY),
        radius: cornerRadius
    )
    ctx.addArc(
        tangent1End: pt(wallX, baseY),
        tangent2End: pt(wallX, roofSlopeAtWall),
        radius: cornerRadius
    )
    ctx.addLine(to: pt(wallX, roofSlopeAtWall))
    ctx.strokePath()

    // Bottom centered pendulum / post
    ctx.beginPath()
    ctx.move(to: pendulumTop)
    ctx.addLine(to: pendulumBottom)
    ctx.strokePath()

    ctx.endTransparencyLayer()
    ctx.restoreGState()

    // 2. Single Precision Accent Dot (Rouge Parler / Coquelicot #F2573D)
    ctx.saveGState()
    if withSubtleDepth {
        ctx.setShadow(
            offset: CGSize(width: 0, height: -h * 0.018),
            blur: h * 0.040,
            color: CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 0.42)
        )
    }
    let dotRect = CGRect(
        x: dotCenter.x - dotRadius,
        y: dotCenter.y - dotRadius,
        width: dotRadius * 2.0,
        height: dotRadius * 2.0
    )
    ctx.setFillColor(accentColor)
    ctx.fillEllipse(in: dotRect)
    ctx.restoreGState()
}

func renderMacIcon(size px: Int) -> CGContext {
    let ctx = makeBitmapContext(size: px, opaque: false)
    let s = CGFloat(px)
    let plateSize = s * (824.0 / 1024.0)
    let origin = (s - plateSize) / 2.0
    let plateRect = CGRect(x: origin, y: origin, width: plateSize, height: plateSize)
    let cornerR = plateSize * 0.225
    let platePath = CGPath(roundedRect: plateRect, cornerWidth: cornerR, cornerHeight: cornerR, transform: nil)

    // Subtle outer elevation shadow
    ctx.saveGState()
    ctx.setShadow(
        offset: CGSize(width: 0, height: -s * 0.014),
        blur: s * 0.032,
        color: CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 0.34)
    )
    ctx.setFillColor(CGColor(srgbRed: 0.10, green: 0.105, blue: 0.12, alpha: 1.0))
    ctx.addPath(platePath)
    ctx.fillPath()
    ctx.restoreGState()

    // Anodized obsidian casing + inner specular rim
    ctx.saveGState()
    ctx.addPath(platePath)
    ctx.clip()
    drawObsidianBackground(in: ctx, rect: plateRect)
    let rimInset = max(1, s * 0.0025)
    let rimRect = plateRect.insetBy(dx: rimInset, dy: rimInset)
    let rimPath = CGPath(
        roundedRect: rimRect,
        cornerWidth: cornerR - rimInset,
        cornerHeight: cornerR - rimInset,
        transform: nil
    )
    ctx.setStrokeColor(CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.14))
    ctx.setLineWidth(max(1.0, s * 0.003))
    ctx.addPath(rimPath)
    ctx.strokePath()
    ctx.restoreGState()

    drawCoucouGlyph(
        in: ctx,
        center: CGPoint(x: s / 2, y: s / 2 + plateSize * 0.008),
        height: plateSize * 0.59,
        primaryColor: swissIvory,
        accentColor: coucouAccent,
        withSubtleDepth: px >= 64
    )
    return ctx
}

func renderIOSIcon(size px: Int) -> CGContext {
    // Full-bleed OPAQUE 1024x1024 RGB — zero transparency, zero white border
    let ctx = makeBitmapContext(size: px, opaque: true)
    let s = CGFloat(px)
    drawObsidianBackground(in: ctx, rect: CGRect(x: 0, y: 0, width: s, height: s))
    drawCoucouGlyph(
        in: ctx,
        center: CGPoint(x: s / 2, y: s / 2 + s * 0.008),
        height: s * 0.59,
        primaryColor: swissIvory,
        accentColor: coucouAccent,
        withSubtleDepth: px >= 64
    )
    return ctx
}

func renderBrandMark(size px: Int) -> CGContext {
    let ctx = makeBitmapContext(size: px, opaque: false)
    let s = CGFloat(px)
    drawCoucouGlyph(
        in: ctx,
        center: CGPoint(x: s / 2, y: s / 2),
        height: s * 0.84,
        primaryColor: templateBlack,
        accentColor: templateBlack,
        withSubtleDepth: false
    )
    return ctx
}

do {
    try resetDir(iosIconDir)
    try resetDir(macIconDir)
    try resetDir(brandMarkDir)

    // 1. iOS AppIcon.appiconset (full-bleed opaque 1024x1024 RGB)
    try writePNG(renderIOSIcon(size: 1024), to: iosIconDir.appendingPathComponent("AppIcon-1024.png"))
    let iosContentsJSON = """
    {
      "images" : [
        {
          "filename" : "AppIcon-1024.png",
          "idiom" : "universal",
          "platform" : "ios",
          "size" : "1024x1024"
        }
      ],
      "info" : {
        "author" : "xcode",
        "version" : 1
      }
    }
    """
    try writeJSON(iosContentsJSON, to: iosIconDir.appendingPathComponent("Contents.json"))

    // 2. macOS Simulator AppIcon.appiconset (all 10 HIG sizes)
    let macSlots: [(size: String, scale: String, px: Int, filename: String)] = [
        ("16x16", "1x", 16, "icon_16x16.png"),
        ("16x16", "2x", 32, "icon_16x16@2x.png"),
        ("32x32", "1x", 32, "icon_32x32.png"),
        ("32x32", "2x", 64, "icon_32x32@2x.png"),
        ("128x128", "1x", 128, "icon_128x128.png"),
        ("128x128", "2x", 256, "icon_128x128@2x.png"),
        ("256x256", "1x", 256, "icon_256x256.png"),
        ("256x256", "2x", 512, "icon_256x256@2x.png"),
        ("512x512", "1x", 512, "icon_512x512.png"),
        ("512x512", "2x", 1024, "icon_512x512@2x.png"),
    ]
    for slot in macSlots {
        try writePNG(renderMacIcon(size: slot.px), to: macIconDir.appendingPathComponent(slot.filename))
    }
    let macImagesJSON = macSlots.map { slot in
        """
            {
              "filename" : "\(slot.filename)",
              "idiom" : "mac",
              "scale" : "\(slot.scale)",
              "size" : "\(slot.size)"
            }
        """
    }.joined(separator: ",\n")
    let macContentsJSON = """
    {
      "images" : [
    \(macImagesJSON)
      ],
      "info" : {
        "author" : "xcode",
        "version" : 1
      }
    }
    """
    try writeJSON(macContentsJSON, to: macIconDir.appendingPathComponent("Contents.json"))

    // 3. Monochrome Template BrandMark.imageset
    let brandSlots: [(scale: String, px: Int, filename: String)] = [
        ("1x", 32, "BrandMark.png"),
        ("2x", 64, "BrandMark@2x.png"),
        ("3x", 96, "BrandMark@3x.png"),
    ]
    for slot in brandSlots {
        try writePNG(renderBrandMark(size: slot.px), to: brandMarkDir.appendingPathComponent(slot.filename))
    }
    let brandContentsJSON = """
    {
      "images" : [
        { "filename" : "BrandMark.png", "idiom" : "universal", "scale" : "1x" },
        { "filename" : "BrandMark@2x.png", "idiom" : "universal", "scale" : "2x" },
        { "filename" : "BrandMark@3x.png", "idiom" : "universal", "scale" : "3x" }
      ],
      "info" : {
        "author" : "xcode",
        "version" : 1
      },
      "properties" : {
        "template-rendering-intent" : "template"
      }
    }
    """
    try writeJSON(brandContentsJSON, to: brandMarkDir.appendingPathComponent("Contents.json"))

    // Ensure root Assets.xcassets Contents.json files exist
    let xcassetsJSON = """
    {
      "info" : {
        "author" : "xcode",
        "version" : 1
      }
    }
    """
    try writeJSON(xcassetsJSON, to: iosAssetsDir.appendingPathComponent("Contents.json"))
    try writeJSON(xcassetsJSON, to: macAssetsDir.appendingPathComponent("Contents.json"))

    print("✓ Generated Coucou Helvet iOS AppIcon (1024x1024 opaque RGB), macOS Simulator AppIcon (10 HIG sizes), and BrandMark.imageset.")
} catch {
    fputs("Error generating Coucou icons: \(error)\n", stderr)
    exit(1)
}
