import SwiftUI

/// Signature "Jouet Tactile" avatar framed by a 12-dot LED ring in the contact's calibrated color.
struct CoucouHaloAvatar: View {
    let name: String
    let color: CoucouContactColor
    var size: CGFloat = 52
    var hasUnread: Bool = false

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var pulse = false

    var body: some View {
        ZStack {
            if size >= 44 {
                ForEach(0..<12, id: \.self) { index in
                    Circle()
                        .fill(color.uiColor.opacity(hasUnread ? 1.0 : 0.72))
                        .frame(width: max(3.5, size * 0.085), height: max(3.5, size * 0.085))
                        .offset(y: -(size * 0.48))
                        .rotationEffect(.degrees(Double(index) * 30))
                }
                .scaleEffect(hasUnread && pulse && !reduceMotion ? 1.05 : 1.0)
            } else {
                Circle()
                    .stroke(color.uiColor, lineWidth: 2.5)
                    .frame(width: size, height: size)
            }

            Circle()
                .fill(color.uiColor.opacity(0.15))
                .frame(width: size * 0.74, height: size * 0.74)
                .overlay(
                    Text(String(name.prefix(1)).uppercased())
                        .font(.system(size: size * 0.34, weight: .bold, design: .rounded))
                        .foregroundStyle(color.uiColor)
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

/// Hardware-synced 12-LED ring preview displayed in Box Setup, NFC Pairing, and Change Wi-Fi sheets.
struct LiveLedRingPreview: View {
    let ringColor: Color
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
                    Circle()
                        .fill(ringColor)
                        .frame(width: 10, height: 10)
                        .offset(y: -46)
                        .rotationEffect(.degrees(Double(i) * 30))
                        .opacity(breathe && !reduceMotion ? 1.0 : 0.65)
                }

                Image(systemName: centerSymbol)
                    .font(.title2.weight(.semibold))
                    .foregroundStyle(ringColor)
            }
            if let caption {
                Text(caption)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(CoucouTheme.inkSecondary)
                    .multilineTextAlignment(.center)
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
