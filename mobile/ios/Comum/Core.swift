import Foundation

struct MalhaError: LocalizedError {
    let text: String
    init(_ text: String) { self.text = text }
    var errorDescription: String? { text }
}

private func take(_ p: UnsafeMutablePointer<CChar>?) -> String? {
    guard let p else { return nil }
    defer { malha_free(p) }
    return String(cString: p)
}

/// Uma sessão do núcleo. Só uma pode existir por vez com a mesma identidade: ou a do
/// aplicativo, com a VPN desligada, ou a da extensão de VPN.
final class Core {
    private let session: OpaquePointer
    private let lock = NSLock()
    private var stopping = false
    private var ended = false
    private var finished: [() -> Void] = []

    /// `heard` roda numa thread própria.
    init(config: String, heard: @escaping (String) -> Void) throws {
        let dir = try FileManager.default.url(
            for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
        var why: UnsafeMutablePointer<CChar>?
        guard let s = malha_start(config, dir.path, "iPhone", &why) else {
            throw MalhaError(take(why) ?? "o núcleo não iniciou")
        }
        session = s
        let thread = Thread { [self] in
            while !isStopping {
                guard let e = take(malha_next(s, 500)) else { continue }
                heard(e)
                // Terminou sozinha: não há mais o que esperar.
                if e.hasPrefix("{\"closed\"") { end() }
            }
            // O que já foi dito antes de parar, como a configuração a guardar.
            while let e = take(malha_next(s, 0)) { heard(e) }
            malha_stop(s)
            lock.lock()
            ended = true
            let f = finished
            lock.unlock()
            f.forEach { $0() }
        }
        thread.name = "malha-eventos"
        thread.start()
    }

    private var isStopping: Bool {
        lock.lock()
        defer { lock.unlock() }
        return stopping
    }

    private func end() {
        lock.lock()
        stopping = true
        lock.unlock()
    }

    /// Devolve o motivo da recusa, se houver.
    func send(_ json: String) -> String? {
        lock.lock()
        defer { lock.unlock() }
        return stopping ? "sessão encerrada" : take(malha_send(session, json))
    }

    /// `done` só roda depois de a sessão terminar e soltar a rede.
    func stop(_ done: @escaping () -> Void) {
        lock.lock()
        stopping = true
        let now = ended
        if !now { finished.append(done) }
        lock.unlock()
        if now { done() }
    }

    static func derive(name: String, password: String, create: Bool) throws -> String {
        var why: UnsafeMutablePointer<CChar>?
        guard let s = take(malha_derive(name, password, create, &why)) else {
            throw MalhaError(take(why) ?? "falha ao preparar a senha")
        }
        return s
    }
}

/// `{"id":…,"do":{comando: argumentos}}`
func envelope(_ id: Int, _ cmd: String, _ args: Any?) -> String {
    let o: [String: Any] = ["id": id, "do": [cmd: args ?? NSNull()]]
    let d = (try? JSONSerialization.data(withJSONObject: o)) ?? Data()
    return String(decoding: d, as: UTF8.self)
}

func parse(_ s: String) -> [String: Any] {
    (try? JSONSerialization.jsonObject(with: Data(s.utf8))) as? [String: Any] ?? [:]
}
