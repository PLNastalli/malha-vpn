import NetworkExtension
import SwiftUI
import UserNotifications

/// Um valor JSON, para ler o que o núcleo manda sem repetir cada estrutura.
struct J {
    let v: Any?
    init(_ v: Any?) { self.v = v is NSNull ? nil : v }
    subscript(k: String) -> J { J((v as? [String: Any])?[k]) }
    var str: String { v as? String ?? "" }
    var text: String? { v as? String }
    var int: Int { (v as? NSNumber)?.intValue ?? 0 }
    var dbl: Double { (v as? NSNumber)?.doubleValue ?? 0 }
    var bool: Bool { (v as? NSNumber)?.boolValue ?? false }
    var arr: [J] { (v as? [Any] ?? []).map(J.init) }
    var isNull: Bool { v == nil }
    var dict: [String: Any] { v as? [String: Any] ?? [:] }
}

struct Message: Identifiable {
    let id = UUID()
    let mine: Bool
    let name: String
    let text: String
}

/// Fala com o núcleo, onde ele estiver: neste processo com a VPN desligada, ou na
/// extensão com ela ligada.
@MainActor final class Client: ObservableObject {
    @Published var view = J(nil)
    @Published var error: String?
    @Published var status = NEVPNStatus.invalid
    /// Conversas por rede (`n:` + tag) ou pessoa (`p:` + id).
    @Published var chats: [String: [Message]] = [:]
    @Published var unread: Set<String> = []
    var reading: String?

    private var core: Core?
    private var starting = false
    private var manager: NETunnelProviderManager?
    private var waits: [Int: CheckedContinuation<J, Error>] = [:]
    private var next = 1
    private var active = false

    var networks: [J] { view["networks"].arr }
    var servers: [J] { view["servers"].arr }
    var options: J { view["options"] }
    var on: Bool { status == .connected || status == .connecting || status == .reasserting }
    func t(_ pt: String, _ en: String) -> String { options["english"].bool ? en : pt }

    init() {
        NotificationCenter.default.addObserver(forName: .NEVPNStatusDidChange, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.changed() }
        }
        Task {
            manager = try? await NETunnelProviderManager.loadAllFromPreferences().first
            changed()
            await poll()
        }
    }

    // ---- quem está com o núcleo

    private func changed() {
        status = manager?.connection.status ?? .invalid
        switch status {
        case .invalid, .disconnected: startLocal()
        case .connected: error = nil
        default: break
        }
    }

    private func startLocal() {
        guard core == nil, !starting else { return }
        do {
            core = try Core(config: Vault.load(power: false)) { e in
                // Gravar aqui, e não na thread principal, garante que `stop` espere por isso.
                if let c = parse(e)["save"] as? String {
                    do { try Vault.save(c) } catch { Task { @MainActor in self.error = error.localizedDescription } }
                    return
                }
                Task { @MainActor in self.heard(e) }
            }
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func stopLocal() async {
        guard let c = core else { return }
        core = nil
        await withCheckedContinuation { done in c.stop { done.resume() } }
        failWaits()
    }

    private func failWaits() {
        let w = waits
        waits = [:]
        w.values.forEach { $0.resume(throwing: MalhaError(t("A VPN mudou de estado. Tente de novo.", "The VPN changed state. Try again."))) }
    }

    func power(_ on: Bool) async throws {
        if !on {
            // Sem isto o iOS religaria sozinho.
            manager?.isOnDemandEnabled = false
            try? await manager?.saveToPreferences()
            manager?.connection.stopVPNTunnel()
            failWaits()
            return
        }
        starting = true
        defer { starting = false }
        let m = manager ?? NETunnelProviderManager()
        let p = NETunnelProviderProtocol()
        p.providerBundleIdentifier = "com.malha.vpn.tunel"
        p.serverAddress = "Malha VPN"
        m.protocolConfiguration = p
        m.localizedDescription = "Malha VPN"
        m.isEnabled = true
        m.onDemandRules = [NEOnDemandRuleConnect()]
        m.isOnDemandEnabled = reconnect
        // Na primeira vez o iOS pede a permissão aqui.
        try await m.saveToPreferences()
        try await m.loadFromPreferences()
        manager = m
        _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])
        await stopLocal()
        do { try m.connection.startVPNTunnel() } catch {
            starting = false
            startLocal()
            throw error
        }
    }

    /// Religar sozinha depois de quedas ou de reiniciar o aparelho.
    var reconnect: Bool {
        get { UserDefaults.standard.object(forKey: "religar") as? Bool ?? true }
        set {
            objectWillChange.send()
            UserDefaults.standard.set(newValue, forKey: "religar")
            guard on, let m = manager else { return }
            m.isOnDemandEnabled = newValue
            Task { try? await m.saveToPreferences() }
        }
    }

    // ---- pedidos e novidades

    @discardableResult
    func ask(_ cmd: String, _ args: Any? = nil) async throws -> J {
        let id = next
        next += 1
        let json = envelope(id, cmd, args)
        if let c = core {
            return try await withCheckedThrowingContinuation { k in
                waits[id] = k
                if let why = c.send(json) { waits.removeValue(forKey: id)?.resume(throwing: MalhaError(why)) }
            }
        }
        guard status == .connected else { throw MalhaError(t("Aguarde a VPN terminar de ligar.", "Wait for the VPN to finish starting.")) }
        if let why = try await message(Data(json.utf8)), !why.isEmpty { throw MalhaError(String(decoding: why, as: UTF8.self)) }
        return try await withCheckedThrowingContinuation { k in
            waits[id] = k
            Task { await fetch() }
        }
    }

    func hub(_ server: String, _ request: Any) async throws -> J {
        try await ask("hub", ["server": server, "request": request])
    }

    private func message(_ d: Data) async throws -> Data? {
        guard let s = manager?.connection as? NETunnelProviderSession else { return nil }
        return try await withCheckedThrowingContinuation { k in
            do { try s.sendProviderMessage(d) { k.resume(returning: $0) } } catch { k.resume(throwing: error) }
        }
    }

    func active(_ on: Bool) {
        active = on
        if !on { reading = nil }
        Task { try? await ask("visible", ["on": on]) }
    }

    private func poll() async {
        while !Task.isCancelled {
            if active { await fetch() }
            // Com uma resposta a caminho, busca mais rápido.
            try? await Task.sleep(nanoseconds: waits.isEmpty ? 1_000_000_000 : 150_000_000)
        }
    }

    private func fetch() async {
        guard core == nil, status == .connected, let d = try? await message(Data()),
            let all = (try? JSONSerialization.jsonObject(with: d)) as? [String]
        else { return }
        all.forEach(heard)
    }

    private func heard(_ json: String) {
        let e = J(parse(json))
        if !e["view"].isNull { view = e["view"] }
        if let n = e["notice"].text { error = n }
        let r = e["reply"]
        if !r.isNull, let k = waits.removeValue(forKey: r["id"].int) {
            if let why = r["error"].text { k.resume(throwing: MalhaError(why)) } else { k.resume(returning: r["ok"]) }
        }
        let c = e["chat"]
        if !c.isNull {
            let target = c["network"].text.map { "n:" + $0 } ?? "p:" + c["peer"].str
            add(target, Message(mine: false, name: c["name"].str, text: c["text"].str))
            if reading != target { unread.insert(target) }
        }
        if let why = e["closed"].text, !why.isEmpty { error = why }
    }

    private func add(_ target: String, _ m: Message) {
        chats[target, default: []].append(m)
        if chats[target]!.count > 500 { chats[target]!.removeFirst() }
    }

    func say(_ target: String, _ text: String) async throws {
        let k = target.hasPrefix("n:") ? "network" : "peer"
        try await ask("chat", [k: String(target.dropFirst(2)), "text": text])
        add(target, Message(mine: true, name: view["name"].str, text: text))
    }

    /// Cria ou entra numa rede P2P. A senha é derivada aqui: a extensão não tem memória.
    func network(_ name: String, _ password: String, create: Bool) async throws {
        let secret = try await Task.detached { try Core.derive(name: name, password: password, create: create) }.value
        try await ask("add", ["name": name, "secret": secret, "create": create])
    }
}
