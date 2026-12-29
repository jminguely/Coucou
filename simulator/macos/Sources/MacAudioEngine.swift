import AVFoundation
import Foundation

/// Lightweight macOS `AVAudioEngine` helper for `CoucouSimulator.app`:
/// captures mono 24 kHz Int16 PCM from the MacBook microphone and plays back decrypted PCM.
final class MacAudioEngine: @unchecked Sendable {
    private let engine = AVAudioEngine()
    private let playerNode = AVAudioPlayerNode()
    private let lock = NSLock()
    private var recordedSamples: [Int16] = []
    private var isCapturing = false

    private let targetFormat = AVAudioFormat(
        commonFormat: .pcmFormatFloat32,
        sampleRate: 24_000,
        channels: 1,
        interleaved: false
    )!

    init() {
        engine.attach(playerNode)
        engine.connect(playerNode, to: engine.mainMixerNode, format: targetFormat)
    }

    func startCapture() {
        lock.lock()
        recordedSamples.removeAll(keepingCapacity: true)
        isCapturing = true
        lock.unlock()

        let input = engine.inputNode
        let hwFormat = input.outputFormat(forBus: 0)
        guard hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else { return }

        let converter = AVAudioConverter(from: hwFormat, to: targetFormat)
        input.removeTap(onBus: 0)
        input.installTap(onBus: 0, bufferSize: 1024, format: hwFormat) { [weak self] buffer, _ in
            guard let self, let converter else { return }
            let ratio = 24_000.0 / hwFormat.sampleRate
            let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 64
            guard let outBuf = AVAudioPCMBuffer(pcmFormat: self.targetFormat, frameCapacity: capacity) else { return }
            var error: NSError?
            var consumed = false
            converter.convert(to: outBuf, error: &error) { _, outStatus in
                if consumed {
                    outStatus.pointee = .noDataNow
                    return nil
                }
                consumed = true
                outStatus.pointee = .haveData
                return buffer
            }
            guard error == nil, let ch = outBuf.floatChannelData?[0] else { return }
            let count = Int(outBuf.frameLength)
            var chunk = [Int16]()
            chunk.reserveCapacity(count)
            for i in 0..<count {
                let clamped = max(-1.0, min(1.0, ch[i]))
                chunk.append(Int16(clamped * 32_767.0))
            }
            self.lock.lock()
            if self.isCapturing {
                self.recordedSamples.append(contentsOf: chunk)
            }
            self.lock.unlock()
        }

        if !engine.isRunning {
            try? engine.start()
        }
    }

    func stopCapture() -> [Int16] {
        engine.inputNode.removeTap(onBus: 0)
        lock.lock()
        isCapturing = false
        let out = recordedSamples
        recordedSamples.removeAll()
        lock.unlock()
        return out
    }

    func play(pcm: [Int16], sampleRate: Double = 24_000, volumePct: UInt8 = 100) {
        guard !pcm.isEmpty else { return }
        let format = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: sampleRate,
            channels: 1,
            interleaved: false
        )!
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(pcm.count)) else {
            return
        }
        buffer.frameLength = AVAudioFrameCount(pcm.count)
        let norm = Float(min(volumePct, 100)) / 100.0
        let gain = pow(norm, 1.5)
        if let ch = buffer.floatChannelData?[0] {
            for i in 0..<pcm.count {
                ch[i] = (Float(pcm[i]) / 32_768.0) * gain
            }
        }
        if !engine.isRunning {
            try? engine.start()
        }
        playerNode.stop()
        playerNode.scheduleBuffer(buffer, at: nil, options: [], completionHandler: nil)
        playerNode.play()
    }

    func playClips(_ clips: [FfiAudioClip]) {
        guard let last = clips.last else { return }
        // Play each clip queued in the same tick sequentially; interrupts stale previous sound.
        if !engine.isRunning {
            try? engine.start()
        }
        playerNode.stop()
        for clip in clips {
            guard !clip.pcmI16.isEmpty else { continue }
            let format = AVAudioFormat(
                commonFormat: .pcmFormatFloat32,
                sampleRate: Double(clip.sampleRateHz),
                channels: 1,
                interleaved: false
            )!
            guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(clip.pcmI16.count)) else {
                continue
            }
            buffer.frameLength = AVAudioFrameCount(clip.pcmI16.count)
            let norm = Float(min(clip.volumePct, 100)) / 100.0
            let gain = pow(norm, 1.5)
            if let ch = buffer.floatChannelData?[0] {
                for i in 0..<clip.pcmI16.count {
                    ch[i] = (Float(clip.pcmI16[i]) / 32_768.0) * gain
                }
            }
            playerNode.scheduleBuffer(buffer, at: nil, options: [], completionHandler: nil)
        }
        if !last.pcmI16.isEmpty {
            playerNode.play()
        }
    }
}
