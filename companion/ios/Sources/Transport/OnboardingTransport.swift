@preconcurrency import CoreBluetooth
import Foundation

/// Shared Coucou BLE GATT UUIDs — identical to `device/src/drivers/ble_framing.rs`.
public enum CoucouBleUUIDs {
    public static var service: CBUUID { CBUUID(string: "C0C00001-434F-5543-4F55-000000000001") }
    public static var rxWrite: CBUUID { CBUUID(string: "C0C00002-434F-5543-4F55-000000000001") }
    public static var txNotify: CBUUID { CBUUID(string: "C0C00003-434F-5543-4F55-000000000001") }
}

/// Nearby Coucou box discovered via BLE service UUID advertising (`C0C00001-...`).
public struct DiscoveredCoucouBox: Identifiable, Hashable, Sendable {
    public let id: UUID
    public let name: String
    public let rssi: Int

    public init(id: UUID, name: String, rssi: Int) {
        self.id = id
        self.name = name
        self.rssi = rssi
    }
}

public enum OnboardingTransportError: Error, LocalizedError {
    case bluetoothPoweredOff
    case bluetoothUnauthorized
    case boxNotFound
    case notConnected
    case invalidFrame
    case timeout

    public var errorDescription: String? {
        switch self {
        case .bluetoothPoweredOff:
            "Le Bluetooth de votre iPhone est désactivé. Activez-le dans le Centre de contrôle."
        case .bluetoothUnauthorized:
            "Autorisez le Bluetooth dans Réglages > Coucou pour installer votre boîte."
        case .boxNotFound:
            "Aucune boîte Coucou trouvée à proximité. Maintenez Rouge + Vert 5 secondes jusqu’à ce que l’anneau scintille en bleu."
        case .notConnected:
            "Connexion Bluetooth perdue avec la boîte."
        case .invalidFrame:
            "Réponse inattendue reçue de la boîte."
        case .timeout:
            "La boîte n’a pas répondu à temps. Rapprochez votre iPhone et réessayez."
        }
    }
}

/// Production iPhone `CoreBluetooth` GATT transport with proximity discovery and
/// `u16 BE` length-prefixed MTU chunking/reassembly matching `device/src/drivers/ble_framing.rs`.
public final class CoreBluetoothOnboardingTransport: NSObject, @unchecked Sendable {
    private let queue = DispatchQueue(label: "ch.helvet.coucou.ble")
    private var central: CBCentralManager?
    private var discoveredPeripherals: [UUID: CBPeripheral] = [:]
    private var discoveredBoxes: [UUID: DiscoveredCoucouBox] = [:]

    private var onDiscoveryUpdate: (@Sendable ([DiscoveredCoucouBox]) -> Void)?
    private var onDiscoveryError: (@Sendable (Error) -> Void)?
    private var isScanning = false

    private var peripheral: CBPeripheral?
    private var rxChar: CBCharacteristic?
    private var txChar: CBCharacteristic?

    private var connectContinuation: CheckedContinuation<Void, Error>?
    private var connectToken: UUID?
    private var responseContinuation: CheckedContinuation<Data, Error>?
    private var responseToken: UUID?
    private var rxBuffer = Data()

    public override init() {
        super.init()
    }

    /// Scans for nearby Coucou boxes advertising `CoucouBleUUIDs.service`, sorting closest first.
    public func startDiscovery(
        onUpdate: @escaping @Sendable ([DiscoveredCoucouBox]) -> Void,
        onError: @escaping @Sendable (Error) -> Void
    ) {
        queue.async {
            self.onDiscoveryUpdate = onUpdate
            self.onDiscoveryError = onError
            self.discoveredPeripherals.removeAll()
            self.discoveredBoxes.removeAll()
            self.isScanning = true

            if let existing = self.central {
                self.beginScanIfPoweredOn(existing)
            } else {
                self.central = CBCentralManager(delegate: self, queue: self.queue)
            }
        }
    }

    public func stopDiscovery() {
        queue.async {
            self.isScanning = false
            self.central?.stopScan()
            self.onDiscoveryUpdate = nil
            self.onDiscoveryError = nil
        }
    }

    /// Connects to a previously discovered Coucou box and waits until TX GATT notifications are active.
    public func connect(to boxID: UUID) async throws {
        try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Void, Error>) in
            queue.async {
                guard let target = self.discoveredPeripherals[boxID], let mgr = self.central else {
                    cont.resume(throwing: OnboardingTransportError.boxNotFound)
                    return
                }
                self.isScanning = false
                mgr.stopScan()
                let token = UUID()
                self.connectToken = token
                self.connectContinuation = cont
                self.rxBuffer.removeAll()
                self.rxChar = nil
                self.txChar = nil
                self.peripheral = target
                target.delegate = self
                mgr.connect(target, options: nil)

                self.queue.asyncAfter(deadline: .now() + 15) {
                    if self.connectToken == token, let pending = self.connectContinuation {
                        self.connectContinuation = nil
                        self.connectToken = nil
                        mgr.cancelPeripheralConnection(target)
                        pending.resume(throwing: OnboardingTransportError.timeout)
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
                let token = UUID()
                self.responseToken = token
                self.responseContinuation = cont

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
                    if self.responseToken == token, let pending = self.responseContinuation {
                        self.responseContinuation = nil
                        self.responseToken = nil
                        pending.resume(throwing: OnboardingTransportError.timeout)
                    }
                }
            }
        }
    }

    public func disconnect() async {
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            queue.async {
                self.isScanning = false
                self.onDiscoveryUpdate = nil
                self.onDiscoveryError = nil
                self.central?.stopScan()
                if let p = self.peripheral {
                    self.central?.cancelPeripheralConnection(p)
                }
                self.peripheral = nil
                self.rxChar = nil
                self.txChar = nil
                self.connectToken = nil
                self.responseToken = nil
                if let pending = self.connectContinuation {
                    self.connectContinuation = nil
                    pending.resume(throwing: OnboardingTransportError.notConnected)
                }
                if let pending = self.responseContinuation {
                    self.responseContinuation = nil
                    pending.resume(throwing: OnboardingTransportError.notConnected)
                }
                cont.resume()
            }
        }
    }

    private func beginScanIfPoweredOn(_ central: CBCentralManager) {
        #if DEBUG
        print("[CoucouBLE] central state=\(central.state.rawValue) isScanning=\(isScanning)")
        #endif
        switch central.state {
        case .poweredOn:
            if isScanning {
                #if DEBUG
                print("[CoucouBLE] scanning for service \(CoucouBleUUIDs.service.uuidString)…")
                #endif
                central.scanForPeripherals(
                    withServices: [CoucouBleUUIDs.service],
                    options: [CBCentralManagerScanOptionAllowDuplicatesKey: true]
                )
            }
        case .poweredOff:
            failAll(OnboardingTransportError.bluetoothPoweredOff)
        case .unauthorized:
            failAll(OnboardingTransportError.bluetoothUnauthorized)
        case .unsupported:
            failAll(OnboardingTransportError.bluetoothPoweredOff)
        default:
            break
        }
    }

    private func failAll(_ error: Error) {
        if let errCb = onDiscoveryError {
            errCb(error)
        }
        connectToken = nil
        if let cont = connectContinuation {
            connectContinuation = nil
            cont.resume(throwing: error)
        }
        responseToken = nil
        if let cont = responseContinuation {
            responseContinuation = nil
            cont.resume(throwing: error)
        }
    }
}

extension CoreBluetoothOnboardingTransport: CBCentralManagerDelegate, CBPeripheralDelegate {
    public func centralManagerDidUpdateState(_ central: CBCentralManager) {
        beginScanIfPoweredOn(central)
    }

    public func centralManager(
        _ central: CBCentralManager,
        didDiscover peripheral: CBPeripheral,
        advertisementData: [String: Any],
        rssi RSSI: NSNumber
    ) {
        let advName = (advertisementData[CBAdvertisementDataLocalNameKey] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let fallbackName = peripheral.name?.trimmingCharacters(in: .whitespacesAndNewlines)
        let displayName = (advName?.isEmpty == false ? advName : nil)
            ?? (fallbackName?.isEmpty == false ? fallbackName : nil)
            ?? "Boîte Coucou"
        let rssiInt = RSSI.intValue == 127 ? -90 : RSSI.intValue
        #if DEBUG
        print("[CoucouBLE] discovered '\(displayName)' id=\(peripheral.identifier) rssi=\(rssiInt) adv=\(advertisementData)")
        #endif

        discoveredPeripherals[peripheral.identifier] = peripheral
        discoveredBoxes[peripheral.identifier] = DiscoveredCoucouBox(
            id: peripheral.identifier,
            name: displayName,
            rssi: rssiInt
        )
        let sorted = discoveredBoxes.values.sorted { lhs, rhs in
            if lhs.rssi != rhs.rssi { return lhs.rssi > rhs.rssi }
            return lhs.name < rhs.name
        }
        onDiscoveryUpdate?(sorted)
    }

    public func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        peripheral.discoverServices([CoucouBleUUIDs.service])
    }

    public func centralManager(
        _ central: CBCentralManager,
        didFailToConnect peripheral: CBPeripheral,
        error: Error?
    ) {
        failAll(error ?? OnboardingTransportError.notConnected)
    }

    public func centralManager(
        _ central: CBCentralManager,
        didDisconnectPeripheral peripheral: CBPeripheral,
        error: Error?
    ) {
        if self.peripheral?.identifier == peripheral.identifier {
            self.rxChar = nil
            self.txChar = nil
            failAll(error ?? OnboardingTransportError.notConnected)
        }
    }

    public func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: Error?) {
        if let error {
            failAll(error)
            return
        }
        guard let svc = peripheral.services?.first(where: { $0.uuid == CoucouBleUUIDs.service }) else {
            failAll(OnboardingTransportError.notConnected)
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
            failAll(error)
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
            failAll(OnboardingTransportError.notConnected)
        }
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didUpdateNotificationStateFor characteristic: CBCharacteristic,
        error: Error?
    ) {
        guard characteristic.uuid == CoucouBleUUIDs.txNotify else { return }
        if let error {
            failAll(error)
            return
        }
        if characteristic.isNotifying, rxChar != nil, let cont = connectContinuation {
            connectContinuation = nil
            connectToken = nil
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
            responseToken = nil
            if let cont = responseContinuation {
                responseContinuation = nil
                cont.resume(throwing: error)
            }
            return
        }
        guard let chunk = characteristic.value else { return }
        rxBuffer.append(chunk)

        guard rxBuffer.count >= 2 else { return }
        let start = rxBuffer.startIndex
        let expectedLen = (Int(rxBuffer[start]) << 8) | Int(rxBuffer[rxBuffer.index(after: start)])
        guard expectedLen > 0, expectedLen <= 4096 else {
            rxBuffer.removeAll()
            responseToken = nil
            if let cont = responseContinuation {
                responseContinuation = nil
                cont.resume(throwing: OnboardingTransportError.invalidFrame)
            }
            return
        }
        guard rxBuffer.count >= 2 + expectedLen else { return }
        let payloadStart = rxBuffer.index(start, offsetBy: 2)
        let payloadEnd = rxBuffer.index(payloadStart, offsetBy: expectedLen)
        let payload = Data(rxBuffer[payloadStart..<payloadEnd])
        // Always rebase remaining bytes so `rxBuffer.startIndex` remains 0.
        rxBuffer = Data(rxBuffer[payloadEnd...])
        responseToken = nil
        if let cont = responseContinuation {
            responseContinuation = nil
            cont.resume(returning: payload)
        }
    }
}
