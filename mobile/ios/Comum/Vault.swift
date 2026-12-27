import Foundation
import Security

/// A configuração, que contém as chaves do aparelho e das redes, guardada no Keychain.
/// O aplicativo e a extensão de VPN dividem o mesmo item, que não sai do aparelho.
enum Vault {
    private static var query: [String: Any] {
        var q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "com.malha.vpn",
            kSecAttrAccount as String: "configuracao",
        ]
        if let group = Bundle.main.object(forInfoDictionaryKey: "MalhaKeychain") as? String,
            !group.hasPrefix("com.") // sem assinatura não há prefixo nem grupo
        {
            q[kSecAttrAccessGroup as String] = group
        }
        return q
    }

    private static func fail(_ s: OSStatus) -> MalhaError {
        MalhaError("Keychain: " + (SecCopyErrorMessageString(s, nil) as String? ?? "\(s)"))
    }

    /// Vazio num aparelho novo. Um erro de leitura não pode virar uma identidade nova.
    static func load(power: Bool) throws -> String {
        var q = query
        q[kSecReturnData as String] = true
        var out: CFTypeRef?
        let s = SecItemCopyMatching(q as CFDictionary, &out)
        if s == errSecItemNotFound { return "" }
        guard s == errSecSuccess, let d = out as? Data else { throw fail(s) }
        // Quem liga a VPN é a extensão; o aplicativo sozinho nunca liga.
        guard var o = (try? JSONSerialization.jsonObject(with: d)) as? [String: Any] else {
            throw MalhaError("a configuração guardada está estragada")
        }
        o["power"] = power
        return String(decoding: try JSONSerialization.data(withJSONObject: o), as: UTF8.self)
    }

    static func save(_ text: String) throws {
        let value: [String: Any] = [
            kSecValueData as String: Data(text.utf8),
            // A VPN pode religar com a tela bloqueada, mas só depois do primeiro desbloqueio.
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        var s = SecItemUpdate(query as CFDictionary, value as CFDictionary)
        if s == errSecItemNotFound {
            s = SecItemAdd(query.merging(value) { $1 } as CFDictionary, nil)
        }
        if s != errSecSuccess { throw fail(s) }
    }
}
