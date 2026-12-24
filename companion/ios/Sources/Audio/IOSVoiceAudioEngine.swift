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

/// Bridges `AVAudioPlayerDelegate` completion back to `@MainActor`.
private final class PlaybackDelegateBridge: NSObject, AVAudioPlayerDelegate, @unchecked Sendable {
    private let onComplete: @MainActor () -> Void

    init(onComplete: @escaping @MainActor () -> Void) {
        self.onComplete = onComplete
    }

    func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        let cb = onComplete
        Task { @MainActor in cb() }
    }

    func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: Error?) {
        let cb = onComplete
        Task { @MainActor in cb() }
    }
}

/// Native iOS voice recorder (`AVAudioEngine`, fresh per capture) & player (`AVAudioPlayer` over WAV).
/// Separating capture and playback avoids `AVAudioSession` category/reset glitches on physical iPhones.
/// Requests microphone permission strictly just-in-time (`PRODUCT.md` / `Helvet` rule).
@MainActor
public final class IOSVoiceAudioEngine {
    public static let shared = IOSVoiceAudioEngine()

    private var recordEngine: AVAudioEngine?
    private let sampleBuffer = AudioSampleBuffer()
    private var audioPlayer: AVAudioPlayer?
    private var playerDelegate: PlaybackDelegateBridge?
    private var progressTimer: Timer?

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

        stopPlayback()
        teardownRecordEngine()

        configureSession(playAndRecord: true)
        sampleBuffer.begin()

        let engine = AVAudioEngine()
        let input = engine.inputNode
        let hwFormat = input.outputFormat(forBus: 0)
        guard hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else {
            _ = sampleBuffer.finish()
            return false
        }

        let target = targetFormat
        let bufferSink = sampleBuffer
        let converter = AVAudioConverter(from: hwFormat, to: target)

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

        engine.prepare()
        do {
            try engine.start()
            recordEngine = engine
            return true
        } catch {
            input.removeTap(onBus: 0)
            _ = sampleBuffer.finish()
            return false
        }
    }

    public func stopRecording() -> [Int16] {
        teardownRecordEngine()
        return sampleBuffer.finish()
    }

    /// Plays 24 kHz mono Int16 PCM reliably over the iPhone loudspeaker via `AVAudioPlayer`,
    /// reporting smooth real-time progress (`0.0 ... 1.0`) for animated waveform bars.
    public func play(
        pcm: [Int16],
        onProgress: (@MainActor (Double) -> Void)? = nil,
        onFinished: (@MainActor () -> Void)? = nil
    ) {
        guard !pcm.isEmpty else {
            onFinished?()
            return
        }
        stopPlayback()
        teardownRecordEngine()
        configureSession(playAndRecord: false)

        let wavData = Self.makeWavData(from: pcm, sampleRate: 24_000)
        do {
            let player = try AVAudioPlayer(data: wavData)
            let delegate = PlaybackDelegateBridge { [weak self] in
                self?.progressTimer?.invalidate()
                self?.progressTimer = nil
                self?.audioPlayer = nil
                self?.playerDelegate = nil
                onProgress?(1.0)
                onFinished?()
            }
            player.delegate = delegate
            player.volume = 1.0
            player.prepareToPlay()
            audioPlayer = player
            playerDelegate = delegate
            onProgress?(0.02)
            if !player.play() {
                audioPlayer = nil
                playerDelegate = nil
                onFinished?()
                return
            }
            if let onProgress {
                let timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
                    Task { @MainActor [weak self] in
                        guard let p = self?.audioPlayer, p.duration > 0 else { return }
                        let frac = max(0.02, min(1.0, p.currentTime / p.duration))
                        onProgress(frac)
                    }
                }
                progressTimer = timer
            }
        } catch {
            onFinished?()
        }
    }

    public func stopPlayback() {
        progressTimer?.invalidate()
        progressTimer = nil
        audioPlayer?.stop()
        audioPlayer = nil
        playerDelegate = nil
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

    /// Wraps raw mono `Int16` PCM samples in a standard 44-byte RIFF/WAVE header.
    private static func makeWavData(from pcm: [Int16], sampleRate: UInt32) -> Data {
        let dataSize = UInt32(pcm.count * 2)
        let riffSize = 36 + dataSize
        let byteRate = sampleRate * 2
        var wav = Data(capacity: Int(44 + dataSize))

        func appendU32(_ v: UInt32) {
            var le = v.littleEndian
            withUnsafeBytes(of: &le) { wav.append(contentsOf: $0) }
        }
        func appendU16(_ v: UInt16) {
            var le = v.littleEndian
            withUnsafeBytes(of: &le) { wav.append(contentsOf: $0) }
        }

        wav.append(contentsOf: [0x52, 0x49, 0x46, 0x46]) // "RIFF"
        appendU32(riffSize)
        wav.append(contentsOf: [0x57, 0x41, 0x56, 0x45]) // "WAVE"
        wav.append(contentsOf: [0x66, 0x6D, 0x74, 0x20]) // "fmt "
        appendU32(16)                                    // PCM fmt chunk size
        appendU16(1)                                     // AudioFormat = 1 (PCM)
        appendU16(1)                                     // NumChannels = 1 (mono)
        appendU32(sampleRate)
        appendU32(byteRate)
        appendU16(2)                                     // BlockAlign
        appendU16(16)                                    // BitsPerSample
        wav.append(contentsOf: [0x64, 0x61, 0x74, 0x61]) // "data"
        appendU32(dataSize)
        for sample in pcm {
            var le = sample.littleEndian
            withUnsafeBytes(of: &le) { wav.append(contentsOf: $0) }
        }
        return wav
    }

    private func teardownRecordEngine() {
        if let engine = recordEngine {
            engine.inputNode.removeTap(onBus: 0)
            engine.stop()
            recordEngine = nil
        }
    }

    private func configureSession(playAndRecord: Bool) {
        let session = AVAudioSession.sharedInstance()
        do {
            if playAndRecord {
                try session.setCategory(
                    .playAndRecord,
                    mode: .default,
                    options: [.defaultToSpeaker, .allowBluetoothHFP]
                )
            } else {
                try session.setCategory(.playback, mode: .default)
            }
            try session.setActive(true)
        } catch {
            // Non-fatal in Simulator environments without audio hardware
        }
    }
}
