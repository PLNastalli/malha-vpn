import Network
import NetworkExtension
import UserNotifications

/// A VPN em si. Roda num processo separado, que o iOS mantém vivo com o aplicativo
/// fechado. Só as faixas das redes virtuais passam por aqui.
final class PacketTunnelProvider: NEPacketTunnelProvider {
    private let queue = DispatchQueue(label: "malha.tunel")
    private var core: Core?
    private var started: ((Error?) -> Void)?
    private var pending: [String] = []
    private var view: String?
    private var lastPoll = Date.distantPast
    private var visible = false
    private var monitor: NWPathMonitor?
    private var path: String?
    private var timer: DispatchSourceTimer?

    /// Pedidos da própria extensão; as respostas não interessam ao aplicativo.
    private static let own = 0

    override func startTunnel(options: [String: NSObject]?, completionHandler: @escaping (Error?) -> Void) {
        queue.async { [self] in
            started = completionHandler
            do {
                let config = try Vault.load(power: true)
                guard !config.isEmpty else { throw MalhaError("abra a Malha VPN antes de ligar a VPN") }
                core = try Core(config: config) { [weak self] e in
                    self?.queue.async { self?.heard(e) }
                }
            } catch {
                return finish(error)
            }
            ask("visible", ["on": false])
            queue.asyncAfter(deadline: .now() + 25) { [weak self] in
                self?.finish(MalhaError("a rede não respondeu a tempo"))
            }
            watch()
        }
    }

    private func finish(_ e: Error?) {
        started?(e)
        started = nil
    }

    private func ask(_ cmd: String, _ args: Any?) {
        _ = core?.send(envelope(Self.own, cmd, args))
    }

    private func watch() {
        let m = NWPathMonitor()
        m.pathUpdateHandler = { [weak self] p in
            guard let self else { return }
            // Wi-Fi para dados, ou outro Wi-Fi: avisa o motor em vez de esperar.
            let now = "\(p.status) \(p.availableInterfaces.first?.name ?? "") \(p.gateways)"
            if let old = path, old != now, p.status == .satisfied { ask("network_change", nil) }
            path = now
        }
        m.start(queue: queue)
        monitor = m
        let t = DispatchSource.makeTimerSource(queue: queue)
        t.schedule(deadline: .now() + 5, repeating: 5, leeway: .seconds(2))
        t.setEventHandler { [weak self] in
            guard let self, visible, lastPoll.timeIntervalSinceNow < -5 else { return }
            // O aplicativo sumiu: menos trabalho e nada acumulando na memória.
            visible = false
            timer?.suspend()
            ask("visible", ["on": false])
        }
        timer = t
    }

    private func heard(_ json: String) {
        let e = parse(json)
        if let c = e["save"] as? String {
            do { try Vault.save(c) } catch { keep(json: ["notice": error.localizedDescription]) }
        } else if let t = e["tun"] as? [[Any]] {
            open(t.compactMap { p in
                guard let ip = p.first as? String, let n = p.last as? Int else { return nil }
                return (ip, n)
            })
        } else if e["view"] != nil {
            view = json
        } else if let why = e["closed"] as? String {
            let error = why.isEmpty ? nil : MalhaError(why)
            if started != nil { finish(error ?? MalhaError("a sessão terminou")) } else { cancelTunnelWithError(error) }
        } else if let r = e["reply"] as? [String: Any], r["id"] as? Int == Self.own {
            return
        } else {
            pending.append(json)
            if pending.count > 300 { pending.removeFirst() }
            if let c = e["chat"] as? [String: Any], !visible, c["notify"] as? Bool == true { notify(c) }
        }
    }

    private func keep(json: [String: Any]) {
        if let d = try? JSONSerialization.data(withJSONObject: json) { pending.append(String(decoding: d, as: UTF8.self)) }
    }

    private func notify(_ c: [String: Any]) {
        let n = UNMutableNotificationContent()
        n.title = c["name"] as? String ?? "Malha VPN"
        n.body = String((c["text"] as? String ?? "").prefix(200))
        n.sound = .default
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: n, trigger: nil))
    }

    private static func mask(_ prefix: Int) -> UInt32 { prefix == 0 ? 0 : UInt32.max << (32 - UInt32(prefix)) }
    private static func text(_ v: UInt32) -> String {
        [24, 16, 8, 0].map { String(v >> UInt32($0) & 255) }.joined(separator: ".")
    }

    private func open(_ ips: [(String, Int)]) {
        let v4 = NEIPv4Settings(addresses: ips.map { $0.0 }, subnetMasks: ips.map { Self.text(Self.mask($0.1)) })
        v4.includedRoutes = ips.map { ip, prefix in
            let n = ip.split(separator: ".").reduce(UInt32(0)) { $0 << 8 | (UInt32($1) ?? 0) } & Self.mask(prefix)
            return NEIPv4Route(destinationAddress: Self.text(n), subnetMask: Self.text(Self.mask(prefix)))
        }
        let s = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: "127.0.0.1")
        s.ipv4Settings = v4
        s.mtu = 1400
        setTunnelNetworkSettings(s) { [weak self] error in
            self?.queue.async {
                guard let self else { return }
                if let error { return self.finish(error) }
                guard let fd = self.utun else { return self.finish(MalhaError("o iOS não entregou o adaptador")) }
                // O núcleo fecha o que recebe; o original é do iOS.
                self.ask("tun", ["fd": Int(dup(fd))])
                self.finish(nil)
            }
        }
    }

    /// O iOS não entrega o descritor do adaptador, mas ele está aberto neste processo.
    private var utun: Int32? {
        var name = [CChar](repeating: 0, count: Int(IFNAMSIZ))
        for fd in Int32(0)...1024 {
            var len = socklen_t(name.count)
            // SYSPROTO_CONTROL = 2, UTUN_OPT_IFNAME = 2
            if getsockopt(fd, 2, 2, &name, &len) == 0, String(cString: name).hasPrefix("utun") { return fd }
        }
        return nil
    }

    /// O aplicativo manda um pedido, ou vazio para buscar as novidades.
    override func handleAppMessage(_ data: Data, completionHandler: ((Data?) -> Void)?) {
        queue.async { [self] in
            lastPoll = Date()
            if !visible {
                visible = true
                timer?.resume()
                ask("visible", ["on": true])
            }
            if !data.isEmpty {
                let refused: String? = core.map { $0.send(String(decoding: data, as: UTF8.self)) } ?? "a VPN está desligando"
                completionHandler?(refused.map { Data($0.utf8) })
                return
            }
            let all = pending + (view.map { [$0] } ?? [])
            pending = []
            view = nil
            completionHandler?(try? JSONSerialization.data(withJSONObject: all))
        }
    }

    override func wake() {
        queue.async { self.ask("network_change", nil) }
    }

    override func stopTunnel(with reason: NEProviderStopReason, completionHandler: @escaping () -> Void) {
        queue.async { [self] in
            monitor?.cancel()
            guard let c = core else { return completionHandler() }
            core = nil
            // Depois da fila: as últimas gravações precisam terminar.
            c.stop { self.queue.async(execute: completionHandler) }
        }
    }
}
