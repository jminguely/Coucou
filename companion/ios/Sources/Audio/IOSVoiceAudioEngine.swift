import AVFoundation
import Foundation

/// Thread-safe PCM sample accumulator for the real-time CoreAudio tap callback.
private final class AudioSampleBuffer: @unchecked Sendable {
    private let lock = NSLock()
    private var samples: [Int16] = []
    private var active = false

    func begin() {
        lock.withLock {
            samples.removeAll(keepingCapacity: true)
            active = true
        }
    }

    func append(_ chunk: [Int16]) {
        lock.withLock {
            if active {
                samples.append(contentsOf: chunk)
            }
        }
    }

    func finish() -> [Int16] {
        lock.withLock {
            active = false
            let out = samples
            samples.removeAll()
            return out
        }
    }
}

/// Native iOS `AVAudioEngine` voice recorder & player (24 kHz mono Int16 PCM).
/// Requests microphone permission strictly just-in-time (`PRODUCT.md` / `Helvet` rule).
@MainActor
public final class IOSVoiceAudioEngine {
    public static let shared = IOSVoiceAudioEngine()

    private let engine = AVAudioEngine()
    private let playerNode = AVAudioPlayerNode()
    private let sampleBuffer = AudioSampleBuffer()
    private var isAttached = false

    private let targetFormat = AVAudioFormat(
        commonFormat: .pcmFormatFloat32,
        sampleRate: 24_000,
        channels: 1,
        interleaved: false
    )!

    private init() {}

    /// Requests microphone access just-in-time and starts capturing 24 kHz mono PCM.
    public func startRecording() async -> Bool {
        let granted = await AVAudioApplication.requestRecordPermission()
        guard granted else { return false }

        configureSession(playAndRecord: true)
        attachPlayerIfNeeded()
        sampleBuffer.begin()

        let input = engine.inputNode
        let hwFormat = input.outputFormat(forBus: 0)
        guard hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else {
            return false
        }

        let target = targetFormat
        let bufferSink = sampleBuffer
        let converter = AVAudioConverter(from: hwFormat, to: target)

        input.removeTap(onBus: 0)
        input.installTap(onBus: 0, bufferSize: 1024, format: hwFormat) { buffer, _ in
            guard let converter else { return }
            let ratio = 24_000.0 / hwFormat.sampleRate
            let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 64
            guard let outBuf = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return }
            var err: NSError?
            var consumed = false
            converter.convert(to: outBuf, error: &err) { _, outStatus in
                if consumed {
                    outStatus.pointee = .noDataNow
                    return nil
                }
                consumed = true
                outStatus.pointee = .haveData
                return buffer
            }
            guard err == nil, let ch = outBuf.floatChannelData?[0] else { return }
            let count = Int(outBuf.frameLength)
            var chunk = [Int16]()
            chunk.reserveCapacity(count)
            for i in 0..<count {
                let clamped = max(-1.0, min(1.0, ch[i]))
                chunk.append(Int16(clamped * 32_767.0))
            }
            bufferSink.append(chunk)
        }

        if !engine.isRunning {
            try? engine.start()
        }
        return true
    }

    public func stopRecording() -> [Int16] {
        engine.inputNode.removeTap(onBus: 0)
        return sampleBuffer.finish()
    }

    public func play(pcm: [Int16], onFinished: (@MainActor () -> Void)? = nil) {
        guard !pcm.isEmpty else {
            onFinished?()
            return
        }
        configureSession(playAndRecord: false)
        attachPlayerIfNeeded()

        guard let buffer = AVAudioPCMBuffer(
            pcmFormat: targetFormat,
            frameCapacity: AVAudioFrameCount(pcm.count)
        ) else {
            onFinished?()
            return
        }
        buffer.frameLength = AVAudioFrameCount(pcm.count)
        if let ch = buffer.floatChannelData?[0] {
            for i in 0..<pcm.count {
                ch[i] = Float(pcm[i]) / 32_768.0
            }
        }
        if !engine.isRunning {
            try? engine.start()
        }
        playerNode.stop()
        playerNode.scheduleBuffer(buffer, at: nil, options: []) {
            if let onFinished {
                Task { @MainActor in onFinished() }
            }
        }
        playerNode.play()
    }

    public func stopPlayback() {
        playerNode.stop()
    }

    public static func extractWaveform(from pcm: [Int16], bars: Int = 28) -> [CGFloat] {
        guard !pcm.isEmpty, bars > 0 else { return CoucouAppStore.sampleWaveform(seed: 1) }
        let chunk = max(1, pcm.count / bars)
        var out: [CGFloat] = []
        out.reserveCapacity(bars)
        for i in 0..<bars {
            let start = i * chunk
            let end = min(pcm.count, start + chunk)
            if start >= end {
                out.append(0.18)
                continue
            }
            var maxAbs: Int32 = 0
            for idx in start..<end {
                maxAbs = max(maxAbs, abs(Int32(pcm[idx])))
            }
            let norm = CGFloat(maxAbs) / 28_000.0
            out.append(max(0.18, min(1.0, norm)))
        }
        return out
    }

    public static func encodePCMBase64(_ pcm: [Int16]) -> String? {
        guard !pcm.isEmpty else { return nil }
        var data = Data(capacity: pcm.count * 2)
        for sample in pcm {
            var le = sample.littleEndian
            withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
        }
        return data.base64EncodedString()
    }

    public static func decodePCMBase64(_ base64: String?) -> [Int16] {
        guard let base64, let data = Data(base64Encoded: base64), data.count >= 2 else {
            return []
        }
        let count = data.count / 2
        var out = [Int16]()
        out.reserveCapacity(count)
        data.withUnsafeBytes { raw in
            for i in 0..<count {
                let lo = UInt16(raw[i * 2])
                let hi = UInt16(raw[i * 2 + 1]) << 8
                out.append(Int16(bitPattern: lo | hi))
            }
        }
        return out
    }

    private func attachPlayerIfNeeded() {
        guard !isAttached else { return }
        engine.attach(playerNode)
        engine.connect(playerNode, to: engine.mainMixerNode, format: targetFormat)
        isAttached = true
    }

    private func configureSession(playAndRecord: Bool) {
        let session = AVAudioSession.sharedInstance()
        do {
            if playAndRecord {
                try session.setCategory(.playAndRecord, mode: .spokenAudio, options: [.defaultToSpeaker, .allowBluetoothHFP])
            } else {
                try session.setCategory(.playback, mode: .spokenAudio)
            }
            try session.setActive(true)
        } catch {
            // Non-fatal in Simulator environments without audio hardware
        }
    }
}
