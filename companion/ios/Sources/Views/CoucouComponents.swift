import SwiftUI

/// Pure SwiftUI vector cuckoo-clock / birdhouse mark matching `scripts/generate-branding.swift`.
/// Crisp at every scale (24 pt toolbar mark to 120 pt hero emblem) with adaptive Light/Dark ink
/// and the signature Coquelicot (`#F2573D`) precision center dot.
struct CoucouBrandMarkView: View {
    var size: CGFloat = 28
    var primaryColor: Color = CoucouTheme.inkPrimary
    var accentColor: Color = CoucouTheme.talkRedFill

    var body: some View {
        Canvas { ctx, canvasSize in
            let h = min(canvasSize.width, canvasSize.height)
            let cx = canvasSize.width * 0.5
            let cy = canvasSize.height * 0.5
            func pt(_ u: CGFloat, _ v: CGFloat) -> CGPoint {
                // Flip Y relative to CoreGraphics (+v is up in generate-branding.swift)
                CGPoint(x: cx + u * h, y: cy - v * h)
            }

            let strokeWidth = h * 0.128
            let style = StrokeStyle(lineWidth: strokeWidth, lineCap: .round, lineJoin: .round)

            let leftEave = pt(-0.435, 0.115)
            let rightEave = pt(0.435, 0.115)
            let apexVertex = pt(0.0, 0.445)
            let apexRadius = h * 0.115

            let wallX: CGFloat = 0.295
            let roofSlopeAtWall: CGFloat = 0.445 - (wallX / 0.435) * (0.445 - 0.115)
            let baseY: CGFloat = -0.250
            let cornerRadius = h * 0.155

            var roof = Path()
            roof.move(to: leftEave)
            roof.addArc(tangent1End: apexVertex, tangent2End: rightEave, radius: apexRadius)
            roof.addLine(to: rightEave)
            ctx.stroke(roof, with: .color(primaryColor), style: style)

            var walls = Path()
            walls.move(to: pt(-wallX, roofSlopeAtWall))
            walls.addArc(tangent1End: pt(-wallX, baseY), tangent2End: pt(0.0, baseY), radius: cornerRadius)
            walls.addArc(tangent1End: pt(wallX, baseY), tangent2End: pt(wallX, roofSlopeAtWall), radius: cornerRadius)
            walls.addLine(to: pt(wallX, roofSlopeAtWall))
            ctx.stroke(walls, with: .color(primaryColor), style: style)

            var pendulum = Path()
            pendulum.move(to: pt(0.0, baseY))
            pendulum.addLine(to: pt(0.0, -0.435))
            ctx.stroke(pendulum, with: .color(primaryColor), style: style)

            let dotCenter = pt(0.0, 0.030)
            let dotRadius = h * 0.078
            let dotRect = CGRect(
                x: dotCenter.x - dotRadius,
                y: dotCenter.y - dotRadius,
                width: dotRadius * 2,
                height: dotRadius * 2
            )
            ctx.fill(Path(ellipseIn: dotRect), with: .color(accentColor))
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// Generous Helvet studio tactile squircle housing the vector Coucou mark
/// (anodized obsidian casing + Swiss Ivory cuckoo-clock + Coquelicot center dot).
struct CoucouHeroEmblem: View {
    var size: CGFloat = 84

    var body: some View {
        let radius = size * 0.24
        ZStack {
            RoundedRectangle(cornerRadius: radius, style: .continuous)
                .fill(
                    LinearGradient(
                        colors: [
                            Color(red: 0.185, green: 0.195, blue: 0.220),
                            Color(red: 0.105, green: 0.112, blue: 0.128),
                            Color(red: 0.068, green: 0.072, blue: 0.085),
                        ],
                        startPoint: .top,
                        endPoint: .bottom
                    )
                )
                .overlay(
                    RoundedRectangle(cornerRadius: radius, style: .continuous)
                        .stroke(Color.white.opacity(0.14), lineWidth: 1)
                )
                .shadow(color: Color.black.opacity(0.18), radius: size * 0.14, y: size * 0.07)

            CoucouBrandMarkView(
                size: size * 0.62,
                primaryColor: Color(red: 0.972, green: 0.968, blue: 0.955),
                accentColor: CoucouTheme.talkRedFill
            )
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// Signature "Jouet Tactile" avatar framed by a 12-dot LED ring in the contact's uni or duotone colors.
struct CoucouHaloAvatar: View {
    let name: String
    let color: CoucouContactColor
    var secondaryColor: CoucouContactColor? = nil
    var size: CGFloat = 52
    var hasUnread: Bool = false

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var pulse = false

    private var effectiveSecondary: CoucouContactColor? {
        guard let sec = secondaryColor, sec != color else { return nil }
        return sec
    }

    var body: some View {
        ZStack {
            if size >= 44 {
                ForEach(0..<12, id: \.self) { index in
                    let dotColor: CoucouContactColor = (effectiveSecondary != nil && index >= 6) ? effectiveSecondary! : color
                    let dotSize = max(4.0, size * 0.09)
                    Circle()
                        .fill(dotColor.uiColor.opacity(hasUnread ? 1.0 : 0.85))
                        .overlay(
                            Circle()
                                .stroke(
                                    dotColor == .neige ? CoucouTheme.inkTertiary.opacity(0.45) : Color.clear,
                                    lineWidth: 0.75
                                )
                        )
                        .frame(width: dotSize, height: dotSize)
                        .offset(y: -(size * 0.48))
                        .rotationEffect(.degrees(Double(index) * 30.0 + 15.0))
                }
                .scaleEffect(hasUnread && pulse && !reduceMotion ? 1.05 : 1.0)
            } else {
                if let sec = effectiveSecondary {
                    Circle()
                        .stroke(
                            AngularGradient(colors: [color.uiColor, sec.uiColor, color.uiColor], center: .center),
                            lineWidth: 2.5
                        )
                        .frame(width: size, height: size)
                } else {
                    Circle()
                        .stroke(color == .neige ? CoucouTheme.inkTertiary : color.uiColor, lineWidth: 2.5)
                        .frame(width: size, height: size)
                }
            }

            let centerFill: AnyShapeStyle = {
                if let sec = effectiveSecondary {
                    let c1 = color == .neige ? CoucouTheme.surfaceSubtle : color.uiColor.opacity(0.18)
                    let c2 = sec == .neige ? CoucouTheme.surfaceSubtle : sec.uiColor.opacity(0.18)
                    return AnyShapeStyle(LinearGradient(colors: [c1, c2], startPoint: .topLeading, endPoint: .bottomTrailing))
                }
                return AnyShapeStyle(color == .neige ? CoucouTheme.surfaceSubtle : color.uiColor.opacity(0.16))
            }()

            let letterColor: Color = {
                if color != .neige { return color.inkOnTint }
                if let sec = effectiveSecondary, sec != .neige { return sec.inkOnTint }
                return CoucouTheme.inkPrimary
            }()

            Circle()
                .fill(centerFill)
                .frame(width: size * 0.74, height: size * 0.74)
                .overlay(
                    Text(String(name.prefix(1)).uppercased())
                        .font(.system(size: size * 0.34, weight: .bold, design: .rounded))
                        .foregroundStyle(letterColor)
                )
        }
        .frame(width: size + 6, height: size + 6)
        .onAppear {
            guard hasUnread, !reduceMotion else { return }
            withAnimation(.easeInOut(duration: 1.5).repeatForever(autoreverses: true)) {
                pulse = true
            }
        }
    }
}

/// Hardware-synced 12-LED ring preview displayed in Box Setup, NFC Pairing (uni & duotone), and Change Wi-Fi sheets.
struct LiveLedRingPreview: View {
    let ringColor: Color
    var secondaryRingColor: Color? = nil
    var primaryNeedsStroke: Bool = false
    var secondaryNeedsStroke: Bool = false
    let centerSymbol: String
    var caption: String? = nil

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var breathe = false

    var body: some View {
        VStack(spacing: 12) {
            ZStack {
                Circle()
                    .fill(CoucouTheme.surface)
                    .frame(width: 128, height: 128)
                    .overlay(Circle().stroke(CoucouTheme.hairline, lineWidth: 1))

                ForEach(0..<12, id: \.self) { i in
                    let isSecondHalf = (secondaryRingColor != nil && i >= 6)
                    let dotColor = isSecondHalf ? (secondaryRingColor ?? ringColor) : ringColor
                    let needsBorder = isSecondHalf ? secondaryNeedsStroke : primaryNeedsStroke
                    Circle()
                        .fill(dotColor)
                        .overlay(
                            Circle()
                                .stroke(needsBorder ? CoucouTheme.inkTertiary.opacity(0.5) : Color.clear, lineWidth: 1)
                        )
                        .frame(width: 11, height: 11)
                        .offset(y: -46)
                        .rotationEffect(.degrees(Double(i) * 30.0 + 15.0))
                        .opacity(breathe && !reduceMotion ? 1.0 : 0.72)
                }

                Image(systemName: centerSymbol)
                    .font(.title2.weight(.semibold))
                    .foregroundStyle(primaryNeedsStroke ? CoucouTheme.inkPrimary : ringColor)
            }
            if let caption {
                Text(caption)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(CoucouTheme.inkSecondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity)
        .onAppear {
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: 1.4).repeatForever(autoreverses: true)) {
                breathe = true
            }
        }
    }
}

/// Responsive voice amplitude waveform inside `VoiceBubbleRow` that scales cleanly
/// to the available width on every iPhone screen size without crowding the duration label.
struct VoiceWaveformView: View {
    let peaks: [CGFloat]
    let progress: Double
    let activeColor: Color

    var body: some View {
        GeometryReader { geo in
            let barCount = max(12, min(28, Int((geo.size.width + 2.5) / 5.5)))
            let sampled = Self.resample(peaks, to: barCount)
            HStack(alignment: .center, spacing: 2.5) {
                ForEach(Array(sampled.enumerated()), id: \.offset) { idx, peak in
                    let fraction = Double(idx) / Double(max(1, sampled.count - 1))
                    Capsule()
                        .fill(fraction <= progress ? activeColor : CoucouTheme.inkTertiary.opacity(0.35))
                        .frame(maxWidth: .infinity)
                        .frame(height: max(5, peak * 26))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .center)
        }
        .frame(maxWidth: .infinity)
        .frame(height: 28)
    }

    private static func resample(_ input: [CGFloat], to count: Int) -> [CGFloat] {
        guard !input.isEmpty, count > 0 else { return Array(repeating: 0.25, count: max(1, count)) }
        if input.count == count { return input }
        return (0..<count).map { i in
            let pos = Double(i) * Double(input.count - 1) / Double(max(1, count - 1))
            return input[min(input.count - 1, max(0, Int(pos.rounded())))]
        }
    }
}
