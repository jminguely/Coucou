import SwiftUI

/// Coucou "Jouet Tactile" (Dieter Rams × Brio) semantic design tokens.
/// Source of truth: `DESIGN.md` (WCAG AA verified in both Light & Dark Mode).
public enum CoucouTheme {
    // MARK: - Tactile Surfaces & Ink

    public static let canvas = Color(lightHex: 0xFAF8F4, darkHex: 0x141312)
    public static let surface = Color(lightHex: 0xFFFFFF, darkHex: 0x1F1D1B)
    public static let surfaceSubtle = Color(lightHex: 0xF2EFE9, darkHex: 0x2A2724)
    public static let hairline = Color(lightHex: 0xE5DFD5, darkHex: 0x35312D)

    /// Distinct tactile bubble surfaces (high clarity in both Light & Dark Mode).
    public static let sentBubbleFill = Color(lightHex: 0xE9F5EE, darkHex: 0x192C22)
    public static let sentBubbleBorder = Color(lightHex: 0xC6E3D1, darkHex: 0x2B4C3A)
    public static let unreadBubbleFill = Color(lightHex: 0xFFFFFF, darkHex: 0x262320)

    public static let inkPrimary = Color(lightHex: 0x1D1B18, darkHex: 0xF7F4EE)
    public static let inkSecondary = Color(lightHex: 0x5A544B, darkHex: 0xB8B0A4)
    public static let inkTertiary = Color(lightHex: 0x756E63, darkHex: 0x91897D)

    // MARK: - Hardware Action Accents (Teko Console Arcade Buttons)

    /// Rouge Parler CTA fill (white ink contrast >= 4.6:1 AA in both modes).
    public static let talkRedFill = Color(lightHex: 0xD93829, darkHex: 0xD93829)
    public static let talkRedGlyph = Color(lightHex: 0xD93829, darkHex: 0xFF695B)

    /// Vert Écouter CTA fill (white ink contrast >= 4.6:1 AA in both modes).
    public static let listenGreenFill = Color(lightHex: 0x1A7F46, darkHex: 0x1E8A4D)
    public static let listenGreenGlyph = Color(lightHex: 0x1A7F46, darkHex: 0x3DD67C)

    /// Strictly reserved for physical breathing-blue BLE setup / Wi-Fi pairing.
    public static let bleBlue = Color(lightHex: 0x1E66B8, darkHex: 0x5CA4F6)

    // MARK: - Semantic States

    public static let statusOnline = listenGreenGlyph
    public static let statusOffline = Color(lightHex: 0xA65E00, darkHex: 0xF2A93B)
    public static let statusQuiet = Color(lightHex: 0x6E44C4, darkHex: 0xA98BFF)
    public static let critical = Color(lightHex: 0xC92A1D, darkHex: 0xFF695B)
}

/// The 8 ultra-distinct contact colors synchronized between SwiftUI and the 12× WS2812B LED ring.
/// Can be used solo (uni) or paired (duotone) for 36+ distinct NFC photo cards.
public enum CoucouContactColor: String, CaseIterable, Identifiable, Sendable {
    case coquelicot
    case mandarine
    case tournesol
    case prairie
    case lagon
    case ciel
    case framboise
    case neige

    public var id: String { rawValue }

    public var frenchName: String {
        switch self {
        case .coquelicot: "Rouge"
        case .mandarine: "Orange"
        case .tournesol: "Jaune"
        case .prairie: "Vert"
        case .lagon: "Turquoise"
        case .ciel: "Bleu"
        case .framboise: "Rose"
        case .neige: "Blanc"
        }
    }

    public var isLightSwatch: Bool {
        self == .neige || self == .tournesol
    }

    public var uiColor: Color {
        switch self {
        case .coquelicot: Color(lightHex: 0xDC2626, darkHex: 0xFF5A52)
        case .mandarine: Color(lightHex: 0xEA640C, darkHex: 0xFF9238)
        case .tournesol: Color(lightHex: 0xE5B000, darkHex: 0xFFD426)
        case .prairie: Color(lightHex: 0x168A45, darkHex: 0x32E06E)
        case .lagon: Color(lightHex: 0x089199, darkHex: 0x26E0DA)
        case .ciel: Color(lightHex: 0x1856D6, darkHex: 0x4E92FF)
        case .framboise: Color(lightHex: 0xD91E7A, darkHex: 0xFF4DA6)
        case .neige: Color(lightHex: 0xF5F3EE, darkHex: 0xFFFFFF)
        }
    }

    /// Adaptive ink color for initials/text when drawn over a tinted swatch of this color.
    public var inkOnTint: Color {
        self == .neige ? CoucouTheme.inkPrimary : uiColor
    }

    /// Pure saturated sRGB tuple matching the gamma-2.2 WS2812B LED ring on Pi 3B.
    public var ledRGB: (UInt8, UInt8, UInt8) {
        switch self {
        case .coquelicot: (0xFF, 0x00, 0x00)
        case .mandarine: (0xFF, 0x5A, 0x00)
        case .tournesol: (0xFF, 0xD4, 0x00)
        case .prairie: (0x00, 0xF0, 0x20)
        case .lagon: (0x00, 0xE5, 0xD8)
        case .ciel: (0x00, 0x38, 0xFF)
        case .framboise: (0xFF, 0x00, 0x88)
        case .neige: (0xFF, 0xF8, 0xEE)
        }
    }
}

private extension Color {
    init(lightHex: UInt32, darkHex: UInt32) {
        #if canImport(UIKit)
        self.init(uiColor: UIColor { traits in
            let hex = traits.userInterfaceStyle == .dark ? darkHex : lightHex
            return UIColor(
                red: CGFloat((hex >> 16) & 0xFF) / 255.0,
                green: CGFloat((hex >> 8) & 0xFF) / 255.0,
                blue: CGFloat(hex & 0xFF) / 255.0,
                alpha: 1.0
            )
        })
        #else
        self.init(
            red: Double((lightHex >> 16) & 0xFF) / 255.0,
            green: Double((lightHex >> 8) & 0xFF) / 255.0,
            blue: Double(lightHex & 0xFF) / 255.0
        )
        #endif
    }
}
