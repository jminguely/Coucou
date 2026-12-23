@preconcurrency import CoreBluetooth
import Foundation

/// Shared Coucou BLE GATT UUIDs — identical to `device/src/drivers/ble_framing.rs`.
public enum CoucouBleUUIDs {
    public static var service: CBUUID { CBUUID(string: "C0C00001-434F-5543-4F55-000000000001") }
    public static var rxWrite: CBUUID { CBUUID(string: "C0C00002-434F-5543-4F55-000000000001") }
    public static var txNotify: CBUUID { CBUUID(string: "C0C00003-434F-5543-4F55-000000000001") }
}

/// Platform-agnostic transport for the encrypted BLE GATT onboarding protocol.
public protocol OnboardingTransport: Sendable {
    func connect(bleName: String) async throws
    func sendFrame(_ data: Data) async throws -> Data
    func disconnect() async
}

public enum OnboardingTransportError: Error, LocalizedError {
    case bluetoothPoweredOff
    case bluetoothUnauthorized
    case boxNotFound(String)
    case notConnected
    case invalidFrame
    case timeout

    public var errorDescription: String? {
        switch self {
        case .bluetoothPoweredOff:
            "Le Bluetooth de votre iPhone est désactivé. Activez-le dans le Centre de contrôle."
        case .bluetoothUnauthorized:
            "Autorisez le Bluetooth dans Réglages > Coucou pour installer votre boîte."
        case .boxNotFound(let name):
            "Boîte « \(name) » introuvable à proximité. Vérifiez que son anneau respire en bleu."
        case .notConnected:
            "Connexion Bluetooth perdue avec la boîte."
        case .invalidFrame:
            "Réponse inattendue reçue de la boîte."
        case .timeout:
            "La boîte n’a pas répondu à temps. Rapprochez votre iPhone et réessayez."
        }
    }
}

/// Production iPhone `CoreBluetooth` GATT transport with `u16 BE` length-prefixed
/// MTU chunking/reassembly matching `device/src/drivers/ble_framing.rs` bit-for-bit.
public final class CoreBluetoothOnboardingTransport: NSObject, OnboardingTransport, @unchecked Sendable {
    private let queue = DispatchQueue(label: "ch.helvet.coucou.ble")
    private var central: CBCentralManager?
    private var targetBleName: String?
    private var peripheral: CBPeripheral?
    private var rxChar: CBCharacteristic?
    private var txChar: CBCharacteristic?

    private var connectContinuation: CheckedContinuation<Void, Error>?
    private var responseContinuation: CheckedContinuation<Data, Error>?
    private var rxBuffer = Data()

    public override init() {
        super.init()
    }

    public func connect(bleName: String) async throws {
        try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Void, Error>) in
            queue.async {
                self.targetBleName = bleName
                self.connectContinuation = cont
                self.rxBuffer.removeAll()
                let mgr = CBCentralManager(delegate: self, queue: self.queue)
                self.central = mgr

                // 15-second scan/connect timeout
                self.queue.asyncAfter(deadline: .now() + 15) {
                    if let pending = self.connectContinuation {
                        self.connectContinuation = nil
                        self.central?.stopScan()
                        pending.resume(throwing: OnboardingTransportError.boxNotFound(bleName))
                    }
                }
            }
        }
    }

    public func sendFrame(_ data: Data) async throws -> Data {
        guard !data.isEmpty, data.count <= 4096 else {
            throw OnboardingTransportError.invalidFrame
        }
        return try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Data, Error>) in
            queue.async {
                guard let peripheral = self.peripheral, let rx = self.rxChar else {
                    cont.resume(throwing: OnboardingTransportError.notConnected)
                    return
                }
                self.rxBuffer.removeAll()
                self.responseContinuation = cont

                // Frame: [len_hi, len_lo, payload...] chunked at negotiated ATT MTU (min 20 B for Pi 3B BLE 4.1)
                let len = UInt16(data.count)
                var framed = Data(capacity: 2 + data.count)
                framed.append(UInt8((len >> 8) & 0xFF))
                framed.append(UInt8(len & 0xFF))
                framed.append(data)

                let maxChunk = max(20, peripheral.maximumWriteValueLength(for: .withResponse))
                var offset = 0
                while offset < framed.count {
                    let end = min(offset + maxChunk, framed.count)
                    let chunk = framed.subdata(in: offset..<end)
                    peripheral.writeValue(chunk, for: rx, type: .withResponse)
                    offset = end
                }

                self.queue.asyncAfter(deadline: .now() + 35) {
                    if let pending = self.responseContinuation {
                        self.responseContinuation = nil
                        pending.resume(throwing: OnboardingTransportError.timeout)
                    }
                }
            }
        }
    }

    public func disconnect() async {
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            queue.async {
                self.central?.stopScan()
                if let p = self.peripheral {
                    self.central?.cancelPeripheralConnection(p)
                }
                self.peripheral = nil
                self.rxChar = nil
                self.txChar = nil
                cont.resume()
            }
        }
    }
}

extension CoreBluetoothOnboardingTransport: CBCentralManagerDelegate, CBPeripheralDelegate {
    public func centralManagerDidUpdateState(_ central: CBCentralManager) {
        switch central.state {
        case .poweredOn:
            central.scanForPeripherals(withServices: [CoucouBleUUIDs.service], options: nil)
        case .poweredOff:
            failConnect(OnboardingTransportError.bluetoothPoweredOff)
        case .unauthorized:
            failConnect(OnboardingTransportError.bluetoothUnauthorized)
        default:
            break
        }
    }

    public func centralManager(
        _ central: CBCentralManager,
        didDiscover peripheral: CBPeripheral,
        advertisementData: [String: Any],
        rssi RSSI: NSNumber
    ) {
        // Never reject based on iOS's stale cached `peripheral.name` (e.g. after a box factory reset
        // changes `Coucou-XXXX` on the same Pi 3B Bluetooth MAC). We already scan strictly for
        // `CoucouBleUUIDs.service`, and `BleHandshakeGate` cryptographically authenticates the exact box!
        if let advName = advertisementData[CBAdvertisementDataLocalNameKey] as? String,
           let target = targetBleName,
           !target.isEmpty,
           !advName.isEmpty,
           advName != target {
            return
        }
        central.stopScan()
        self.peripheral = peripheral
        peripheral.delegate = self
        central.connect(peripheral, options: nil)
    }

    public func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        peripheral.discoverServices([CoucouBleUUIDs.service])
    }

    public func centralManager(
        _ central: CBCentralManager,
        didFailToConnect peripheral: CBPeripheral,
        error: Error?
    ) {
        failConnect(error ?? OnboardingTransportError.notConnected)
    }

    public func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: Error?) {
        if let error {
            failConnect(error)
            return
        }
        guard let svc = peripheral.services?.first(where: { $0.uuid == CoucouBleUUIDs.service }) else {
            failConnect(OnboardingTransportError.notConnected)
            return
        }
        peripheral.discoverCharacteristics([CoucouBleUUIDs.rxWrite, CoucouBleUUIDs.txNotify], for: svc)
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didDiscoverCharacteristicsFor service: CBService,
        error: Error?
    ) {
        if let error {
            failConnect(error)
            return
        }
        for char in service.characteristics ?? [] {
            if char.uuid == CoucouBleUUIDs.rxWrite {
                rxChar = char
            } else if char.uuid == CoucouBleUUIDs.txNotify {
                txChar = char
                peripheral.setNotifyValue(true, for: char)
            }
        }
        if rxChar == nil || txChar == nil {
            failConnect(OnboardingTransportError.notConnected)
        }
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didUpdateNotificationStateFor characteristic: CBCharacteristic,
        error: Error?
    ) {
        guard characteristic.uuid == CoucouBleUUIDs.txNotify else { return }
        if let error {
            failConnect(error)
            return
        }
        if characteristic.isNotifying, rxChar != nil, let cont = connectContinuation {
            connectContinuation = nil
            cont.resume()
        }
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didUpdateValueFor characteristic: CBCharacteristic,
        error: Error?
    ) {
        guard characteristic.uuid == CoucouBleUUIDs.txNotify else { return }
        if let error {
            if let cont = responseContinuation {
                responseContinuation = nil
                cont.resume(throwing: error)
            }
            return
        }
        guard let chunk = characteristic.value else { return }
        rxBuffer.append(chunk)

        guard rxBuffer.count >= 2 else { return }
        let expectedLen = (Int(rxBuffer[0]) << 8) | Int(rxBuffer[1])
        guard expectedLen > 0, expectedLen <= 4096 else {
            rxBuffer.removeAll()
            if let cont = responseContinuation {
                responseContinuation = nil
                cont.resume(throwing: OnboardingTransportError.invalidFrame)
            }
            return
        }
        guard rxBuffer.count >= 2 + expectedLen else { return }
        let payload = rxBuffer.subdata(in: 2..<(2 + expectedLen))
        rxBuffer.removeFirst(2 + expectedLen)
        if let cont = responseContinuation {
            responseContinuation = nil
            cont.resume(returning: payload)
        }
    }

    private func failConnect(_ error: Error) {
        if let cont = connectContinuation {
            connectContinuation = nil
            cont.resume(throwing: error)
        }
    }
}

#if DEBUG && targetEnvironment(simulator)
/// Simulator-only loopback adapter to test 100% of BLE QR + Wi-Fi onboarding
/// against `CoucouSimulator.app` on macOS. Never compiled into TestFlight/Release builds.
public final class SimLoopbackOnboardingTransport: OnboardingTransport {
    public init() {}

    public func connect(bleName: String) async throws {
        _ = bleName
    }

    public func sendFrame(_ data: Data) async throws -> Data {
        return data
    }

    public func disconnect() async {}
}
#endif

public enum OnboardingTransportFactory {
    public static func makeDefault() -> any OnboardingTransport {
        #if DEBUG && targetEnvironment(simulator)
        return SimLoopbackOnboardingTransport()
        #else
        return CoreBluetoothOnboardingTransport()
        #endif
    }
}
