import Foundation

#if DEBUG && targetEnvironment(simulator)
/// Simulator-only HTTP/JSON client talking to `CoucouSimulator.app` on `127.0.0.1:<sim_port>`.
/// Strictly excluded from real iPhone and TestFlight/Release builds (`#if DEBUG && targetEnvironment(simulator)`).
public enum SimBoxBridgeClient {
    public struct ParsedSetupQr: Sendable {
        public let bleName: String
        public let secretB64: String
        public let simPort: Int
    }

    public struct EnrollResponse: Decodable, Sendable {
        public let box_node_id_hex: String
        public let peer_node_id_hex: String
        public let box_name: String
    }

    public struct StatusPeer: Decodable, Sendable {
        public let node_id_hex: String
        public let display_name: String
        public let role: String
        public let color: String
        public let card_uid: String?
    }

    public struct StatusResponse: Decodable, Sendable {
        public let box_name: String
        public let box_node_id_hex: String
        public let wifi_online: Bool
        public let wifi_ssid: String?
        public let is_nfc_pairing: Bool
        public let peers: [StatusPeer]
    }

    public struct PulledOutboxMessage: Decodable, Sendable {
        public let msg_id: String
        public let duration_ms: Int
        public let created_at_utc: Int
        public let pcm_i16_b64: String?
    }

    public struct PullOutboxResponse: Decodable, Sendable {
        public let messages: [PulledOutboxMessage]
    }

    private struct ErrorResponse: Decodable {
        let error: String
    }

    public enum BridgeError: Error, LocalizedError {
        case invalidQr
        case server(String)

        public var errorDescription: String? {
            switch self {
            case .invalidQr:
                "QR code invalide. Copiez le QR depuis CoucouSimulator.app puis collez-le ici."
            case .server(let msg):
                msg
            }
        }
    }

    public static func parseSetupQr(_ raw: String) -> ParsedSetupQr? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let comps = URLComponents(string: trimmed),
              comps.scheme == "coucou",
              comps.host == "setup",
              let items = comps.queryItems else {
            return nil
        }
        let dict = Dictionary(uniqueKeysWithValues: items.compactMap { item in
            item.value.map { (item.name, $0) }
        })
        guard let ble = dict["ble"],
              let secret = dict["secret"] else {
            return nil
        }
        let port = dict["sim_port"].flatMap(Int.init) ?? 19420
        return ParsedSetupQr(bleName: ble, secretB64: secret, simPort: port)
    }

    public static func enroll(
        port: Int,
        qrSecretB64: String,
        adminName: String,
        wifiSsid: String,
        wifiPass: String,
        boxName: String
    ) async throws -> EnrollResponse {
        let body: [String: String] = [
            "qr_secret_b64": qrSecretB64,
            "admin_name": adminName,
            "wifi_ssid": wifiSsid,
            "wifi_pass": wifiPass,
            "box_name": boxName,
        ]
        return try await post(port: port, path: "/sim/enroll", payload: body)
    }

    public static func fetchStatus(port: Int) async throws -> StatusResponse {
        let url = URL(string: "http://127.0.0.1:\(port)/sim/status")!
        let (data, resp) = try await URLSession.shared.data(from: url)
        try checkResponse(resp, data: data)
        return try JSONDecoder().decode(StatusResponse.self, from: data)
    }

    public static func previewLed(port: Int, colorId: String) async {
        let body = ["color": colorId]
        let _: [String: Bool]? = try? await post(port: port, path: "/sim/preview-led", payload: body)
    }

    public static func startNfcPairing(port: Int, peerNodeIdHex: String, colorId: String) async throws {
        let body = [
            "peer_node_id_hex": peerNodeIdHex,
            "color": colorId,
        ]
        let _: [String: Bool] = try await post(port: port, path: "/sim/start-nfc-pairing", payload: body)
    }

    public static func sendVoice(
        port: Int,
        peerNodeIdHex: String,
        durationMs: Int,
        pcmI16Base64: String? = nil
    ) async throws {
        struct Payload: Encodable {
            let peer_node_id_hex: String
            let duration_ms: Int
            let pcm_i16_b64: String?
        }
        let _: [String: String] = try await post(
            port: port,
            path: "/sim/send-voice",
            payload: Payload(
                peer_node_id_hex: peerNodeIdHex,
                duration_ms: durationMs,
                pcm_i16_b64: pcmI16Base64
            )
        )
    }

    public static func updateSettings(
        port: Int,
        maxVolumePct: Int,
        quietStartMin: Int,
        quietEndMin: Int
    ) async {
        struct Payload: Encodable {
            let max_volume_pct: Int
            let quiet_start_min: Int
            let quiet_end_min: Int
        }
        let _: [String: Bool]? = try? await post(
            port: port,
            path: "/sim/settings",
            payload: Payload(
                max_volume_pct: maxVolumePct,
                quiet_start_min: quietStartMin,
                quiet_end_min: quietEndMin
            )
        )
    }

    public static func pullOutbox(port: Int, peerNodeIdHex: String) async throws -> [PulledOutboxMessage] {
        let body = ["peer_node_id_hex": peerNodeIdHex]
        let resp: PullOutboxResponse = try await post(port: port, path: "/sim/pull-outbox", payload: body)
        return resp.messages
    }

    private static func post<Req: Encodable, Res: Decodable>(
        port: Int,
        path: String,
        payload: Req
    ) async throws -> Res {
        let url = URL(string: "http://127.0.0.1:\(port)\(path)")!
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.httpBody = try JSONEncoder().encode(payload)
        let (data, resp) = try await URLSession.shared.data(for: req)
        try checkResponse(resp, data: data)
        return try JSONDecoder().decode(Res.self, from: data)
    }

    private static func checkResponse(_ resp: URLResponse, data: Data) throws {
        guard let http = resp as? HTTPURLResponse else { return }
        if !(200...299).contains(http.statusCode) {
            if let err = try? JSONDecoder().decode(ErrorResponse.self, from: data) {
                throw BridgeError.server(err.error)
            }
            throw BridgeError.server("Erreur simulateur (HTTP \(http.statusCode))")
        }
    }
}
#endif
