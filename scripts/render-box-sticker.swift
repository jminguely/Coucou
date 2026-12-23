#!/usr/bin/env swift
// Renders a print-ready A6 PDF (105 × 148 mm) containing:
// 1) Cut-out underside QR sticker for the Teko 215P.5 box
// 2) Parent quick-start card to slip inside the gift box
//
// Usage:
//   swift scripts/render-box-sticker.swift "<BLE_NAME>" "<NODE_ID_HEX>" "<QR_URI>" "<OUT_PDF>"

import AppKit
import CoreGraphics
import CoreImage
import Foundation

guard CommandLine.arguments.count >= 5 else {
    fputs("Usage: render-box-sticker.swift <ble_name> <node_id> <qr_uri> <out_pdf>\n", stderr)
    exit(1)
}

let bleName = CommandLine.arguments[1]
let nodeId = CommandLine.arguments[2]
let qrUri = CommandLine.arguments[3]
let outPath = CommandLine.arguments[4]

// A6 dimensions in PostScript points (72 pt = 25.4 mm): 105 × 148 mm ≈ 297.6 × 419.5 pt
var mediaBox = CGRect(x: 0, y: 0, width: 297.6, height: 419.5)
let outUrl = URL(fileURLWithPath: outPath)
try? FileManager.default.createDirectory(
    at: outUrl.deletingLastPathComponent(),
    withIntermediateDirectories: true
)

guard let ctx = CGContext(outUrl as CFURL, mediaBox: &mediaBox, nil) else {
    fputs("Failed to create PDF context at \(outPath)\n", stderr)
    exit(1)
}

// Generate sharp QR CGImage
let filter = CIFilter(name: "CIQRCodeGenerator")!
filter.setValue(qrUri.data(using: .utf8), forKey: "inputMessage")
filter.setValue("M", forKey: "inputCorrectionLevel")
let ciImg = filter.outputImage!.transformed(by: CGAffineTransform(scaleX: 12, y: 12))
let ciCtx = CIContext()
guard let qrCg = ciCtx.createCGImage(ciImg, from: ciImg.extent) else {
    fputs("Failed to render QR code image\n", stderr)
    exit(1)
}

ctx.beginPDFPage(nil)

// Warm cream background (#FAF8F4)
ctx.setFillColor(red: 0.98, green: 0.973, blue: 0.957, alpha: 1.0)
ctx.fill(mediaBox)

let nsCtx = NSGraphicsContext(cgContext: ctx, flipped: false)
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = nsCtx

func drawText(_ text: String, rect: CGRect, font: NSFont, color: NSColor, align: NSTextAlignment = .center) {
    let style = NSMutableParagraphStyle()
    style.alignment = align
    style.lineSpacing = 2.5
    let attrs: [NSAttributedString.Key: Any] = [
        .font: font,
        .foregroundColor: color,
        .paragraphStyle: style,
    ]
    NSAttributedString(string: text, attributes: attrs).draw(in: rect)
}

let inkPrimary = NSColor(calibratedRed: 0.11, green: 0.106, blue: 0.10, alpha: 1.0)
let inkSecondary = NSColor(calibratedRed: 0.38, green: 0.365, blue: 0.34, alpha: 1.0)
let coucouRed = NSColor(calibratedRed: 0.85, green: 0.24, blue: 0.18, alpha: 1.0)

// --- Top half: Cut-out underside QR sticker (dashed border) ---
let stickerRect = CGRect(x: 34, y: 196, width: 229.6, height: 204)
ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
let stickerPath = CGPath(roundedRect: stickerRect, cornerWidth: 12, cornerHeight: 12, transform: nil)
ctx.addPath(stickerPath)
ctx.fillPath()

ctx.saveGState()
ctx.setStrokeColor(red: 0.65, green: 0.63, blue: 0.60, alpha: 1)
ctx.setLineWidth(1.0)
ctx.setLineDash(phase: 0, lengths: [4, 4])
ctx.addPath(stickerPath)
ctx.strokePath()
ctx.restoreGState()

drawText(
    "Coucou • \(bleName)",
    rect: CGRect(x: 40, y: 372, width: 217.6, height: 20),
    font: NSFont.systemFont(ofSize: 13, weight: .bold),
    color: inkPrimary
)

// Draw QR code crisp (no antialiasing blur)
ctx.saveGState()
ctx.interpolationQuality = .none
ctx.draw(qrCg, in: CGRect(x: 84, y: 236, width: 129.6, height: 129.6))
ctx.restoreGState()

let shortId = String(nodeId.prefix(12))
drawText(
    "Autocollant à coller sous la boîte • ID \(shortId)",
    rect: CGRect(x: 40, y: 204, width: 217.6, height: 24),
    font: NSFont.monospacedSystemFont(ofSize: 8.5, weight: .medium),
    color: inkSecondary
)

// --- Bottom half: Parent Quick-Start Card ---
drawText(
    "Bienvenue sur Coucou !",
    rect: CGRect(x: 24, y: 156, width: 249.6, height: 24),
    font: NSFont.systemFont(ofSize: 15, weight: .bold),
    color: coucouRed,
    align: .left
)

let guide = """
1. Branchez la boîte sur secteur (anneau bleu).
2. Ouvrez l’app Coucou (TestFlight) sur iPhone, touchez « Configurer une boîte » et scannez le QR code sous la boîte.
3. Associez les cartes photo NFC et envoyez votre premier coucou !

Changer de Wi-Fi plus tard ? Maintenez les boutons Rouge + Vert ensemble 5 secondes jusqu’à l’anneau bleu.
Zéro cloud · Chiffrement de bout en bout local.
"""
drawText(
    guide,
    rect: CGRect(x: 24, y: 22, width: 249.6, height: 130),
    font: NSFont.systemFont(ofSize: 9.5, weight: .regular),
    color: inkPrimary,
    align: .left
)

NSGraphicsContext.restoreGraphicsState()
ctx.endPDFPage()
ctx.closePDF()

print("✓ Rendered A6 sticker PDF: \(outPath)")
