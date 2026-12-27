import SwiftUI

struct ServersPage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme

    var body: some View {
        let c = client
        Page(th, c.t("Servidores", "Servers")) {
            ForEach(c.servers.indices, id: \.self) { i in
                let s = c.servers[i]
                let on = s["online"].bool
                Button { nav.go(.server(s["id"].str)) } label: {
                    Card(th) {
                        Text(s["name"].str).font(th.font(17, bold: true)).foregroundColor(th.text)
                        Text(on ? "Online" : !s["enabled"].bool ? c.t("Desativado", "Disabled")
                            : !c.on ? c.t("Ligue a VPN para se conectar", "Turn the VPN on to connect")
                            : s["error"].text ?? c.t("Conectando…", "Connecting…"))
                            .font(th.font(14)).foregroundColor(on ? th.status : th.warn)
                    }
                }
            }
            Buttons(th, [
                Act(c.t("Usar convite", "Use invite")) { nav.go(.invite("")) },
                Act(c.t("Adicionar servidor", "Add server")) {
                    nav.form = Form_(title: c.t("Adicionar servidor", "Add server"),
                        text: c.t("Cole o endereço completo: identidade@endereço:porta. A identidade garante que ninguém se passe pelo servidor.",
                            "Paste the full address: identity@address:port. The identity ensures nobody can impersonate the server."),
                        fields: [.text(c.t("Endereço", "Address")), .text(c.t("Senha (se houver)", "Password (if any)"), secret: true)]) { v in
                        try await c.ask("add_server", ["address": v[0], "password": v[1]])
                    }
                },
            ])
            Text(c.t("O iOS não deixa um aplicativo hospedar um servidor em segundo plano. Hospede num computador, VPS ou Android e administre daqui.",
                "iOS does not let an app host a server in the background. Host on a computer, VPS or Android and manage it from here."))
                .font(th.font(13)).foregroundColor(th.dim)
        }
    }
}

/// Busca `kind` no servidor enquanto a página está aberta.
@MainActor private func watch(_ client: Client, _ server: String, _ request: Any, _ kind: String, _ set: (J) -> Void) async {
    while !Task.isCancelled {
        if client.servers.first(where: { $0["id"].str == server })?["online"].bool == true,
            let r = try? await client.hub(server, request), !Task.isCancelled
        {
            set(r[kind])
        }
        try? await Task.sleep(nanoseconds: 3_000_000_000)
    }
}

struct ServerPage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme
    let id: String
    @State private var tab = 0
    @State private var data = J(nil)
    private let kinds = ["Networks", "Status", "Users", "Events"]

    var body: some View {
        let c = client
        let s = c.servers.first { $0["id"].str == id } ?? J(nil)
        let admin = s["online"].bool && s["admin"].bool
        Page(th, s["name"].str) {
            if !s["description"].str.isEmpty { Text(s["description"].str).font(th.font(14)).foregroundColor(th.dim) }
            Text(c.t("Identidade: ", "Identity: ") + s["fingerprint"].str).font(th.font(13)).foregroundColor(th.dim)
            Buttons(th, acts(s, admin))
            if admin {
                Picker("", selection: $tab) {
                    Text(c.t("Redes", "Networks")).tag(0)
                    Text(c.t("Painel", "Dashboard")).tag(1)
                    Text(c.t("Usuários", "Users")).tag(2)
                    Text(c.t("Histórico", "History")).tag(3)
                }
                .pickerStyle(.segmented)
                switch tab {
                case 1: if !data.isNull { dashboard }
                case 2: ForEach(data.arr.indices, id: \.self) { user(data.arr[$0]) }
                case 3:
                    Card(th) {
                        ForEach(data.arr.prefix(200).indices, id: \.self) { i in
                            Text(date(data.arr[i]["at"]) + "  " + data.arr[i]["actor"].str).font(th.font(12)).foregroundColor(th.dim)
                            Text(data.arr[i]["text"].str).font(th.font(14)).foregroundColor(th.text)
                        }
                    }
                default: networks(data.arr)
                }
            } else {
                networks(c.networks.filter { $0["server"].str == id })
            }
        }
        .task(id: "\(tab)\(admin)") {
            data = J(nil)
            if admin { await watch(c, id, kinds[tab], kinds[tab]) { data = $0 } }
        }
    }

    private var dashboard: some View {
        let (c, d) = (client, data)
        let up = d["uptime"].int
        return Card(th) {
            Group {
                Pair(th, c.t("Versão", "Version"), d["version"].str)
                Pair(th, c.t("No ar há", "Uptime"), "\(up / 86400) d \(up / 3600 % 24) h \(up / 60 % 60) min")
                Pair(th, "CPU", String(format: "%.1f %%", d["cpu"].dbl))
                Pair(th, c.t("Memória", "Memory"), bytes(d["memory"]))
                Pair(th, c.t("Conectados", "Connected"), "\(d["online"].int) / \(d["users"].int)")
            }
            Group {
                Pair(th, c.t("Redes", "Networks"), "\(d["networks"].int)")
                Pair(th, c.t("Diretas / por relay", "Direct / relayed"), "\(d["direct"].int) / \(d["relayed"].int)")
                Pair(th, c.t("Ping / perda", "Ping / loss"), "\(d["rtt_ms"].int) ms / " + String(format: "%.2f %%", d["loss"].dbl))
                Pair(th, c.t("Relay recebeu / enviou", "Relay in / out"), bytes(d["relay_rx"]) + " / " + bytes(d["relay_tx"]))
            }
        }
    }

    private func user(_ u: J) -> some View {
        let c = client
        let (uid, name) = (u["id"].str, u["name"].str)
        let (admin, banned) = (u["admin"].bool, u["banned"].bool)
        func act(_ s: String, _ a: Any) -> Act {
            Act(s) { nav.confirm("\(s): \(name)?", s) { _ = try await c.hub(id, ["User": ["id": uid, "action": a]]) } }
        }
        return Card(th) {
            Text(name + (admin ? "  admin" : "") + (banned ? c.t("  banido", "  banned") : "")).font(th.font(16, bold: true)).foregroundColor(th.text)
            Text(u["online"].bool ? "online" : c.t("visto em ", "seen ") + date(u["seen"])).font(th.font(13)).foregroundColor(th.dim)
            if uid != c.view["id"].str {
                Buttons(th, [
                    act(admin ? c.t("Tirar admin", "Remove admin") : c.t("Tornar admin", "Make admin"), ["Admin": !admin]),
                    act(banned ? c.t("Perdoar", "Unban") : c.t("Banir", "Ban"), ["Ban": !banned]),
                    act(c.t("Excluir", "Delete"), "Remove"),
                ])
            }
        }
    }

    @ViewBuilder private func networks(_ list: [J]) -> some View {
        if list.isEmpty { Text(client.t("Nenhuma rede ainda.", "No networks yet.")).font(th.font(14)).foregroundColor(th.dim) }
        ForEach(list.indices, id: \.self) { i in
            Button { nav.go(.hub(id, list[i]["id"].str)) } label: {
                Card(th) {
                    Text(list[i]["name"].str).font(th.font(16, bold: true)).foregroundColor(th.text)
                    Text("\(list[i]["members"].arr.count) " + client.t("membro(s)", "member(s)")).font(th.font(13)).foregroundColor(th.dim)
                }
            }
        }
    }

    private func acts(_ s: J, _ admin: Bool) -> [Act] {
        let c = client
        var list: [Act] = []
        if s["online"].bool && s["can_create"].bool {
            list.append(Act(c.t("Nova rede", "New network")) {
                nav.form = Form_(title: c.t("Nova rede", "New network"), fields: [.text(c.t("Nome", "Name")), .text(c.t("Descrição", "Description")),
                    .text(c.t("Faixa de IPs (opcional)", "IP range (optional)"))]) { v in
                    try await c.ask("create_on", ["server": id, "name": v[0], "description": v[1], "subnet": v[2]])
                }
            })
        }
        let (remove, restore, restart) = (c.t("Remover", "Remove"), c.t("Restaurar", "Restore"), c.t("Reiniciar", "Restart"))
        list += [
            Act(s["enabled"].bool ? c.t("Desativar", "Disable") : c.t("Ativar", "Enable")) { nav.run { try await c.ask("toggle_server", ["id": id]) } },
            Act(remove) {
                nav.confirm(c.t("Remover este servidor da lista? Você continua membro das redes dele.", "Remove this server from the list? You stay a member of its networks."), remove) {
                    try await c.ask("remove_server", ["id": id])
                    nav.back()
                }
            },
        ]
        guard admin else { return list }
        return list + [
            Act(c.t("Configurações", "Settings")) { nav.run { try await settings() } },
            Act(c.t("Senha de entrada", "Entry password")) {
                nav.form = Form_(title: c.t("Senha de entrada", "Entry password"),
                    text: c.t("Quem souber entra no servidor sem convite, mas não nas redes. Vazia, tira a senha.",
                        "Anyone who knows it can enter the server without an invite, but not its networks. Empty removes it."),
                    fields: [.text(c.t("Nova senha", "New password"), secret: true)]) { v in
                    _ = try await c.hub(id, ["ServerPassword": v[0].isEmpty ? NSNull() : v[0] as Any])
                }
            },
            Act(c.t("Salvar cópia", "Save backup")) {
                nav.run { nav.exporting = TextFile(name: "malha-servidor.json", text: try await c.hub(id, "Export")["Export"].str) }
            },
            Act(c.t("Restaurar cópia", "Restore backup")) {
                nav.pick { text in
                    nav.confirm(c.t("Restaurar esta cópia? As redes, os membros e os convites atuais serão substituídos.",
                        "Restore this backup? Current networks, members and invites are replaced."), restore) { _ = try await c.hub(id, ["Import": text]) }
                }
            },
            Act(restart) { nav.confirm(c.t("Reiniciar o servidor?", "Restart the server?"), restart) { _ = try await c.hub(id, "Restart") } },
        ]
    }

    private func settings() async throws {
        let c = client
        let s = try await c.hub(id, "Settings")["Settings"]
        func text(_ k: String, _ label: String) -> (String, Field) { (k, .text(label, s[k].text ?? "")) }
        func num(_ k: String, _ label: String) -> (String, Field) { (k, .text(label, "\(s[k].int)")) }
        func flag(_ k: String, _ label: String) -> (String, Field) { (k, .choice(label, [c.t("Sim", "Yes"), c.t("Não", "No")], s[k].bool ? 0 : 1)) }
        let fields = [
            text("name", c.t("Nome", "Name")), text("description", c.t("Descrição", "Description")),
            flag("public", c.t("Aberto a qualquer pessoa", "Open to anyone")), flag("admins_create", c.t("Só admins criam redes", "Only admins create networks")),
            ("addrs", Field.text(c.t("Domínio ou IP público", "Domain or public IP"), s["addrs"].arr.map(\.str).joined(separator: ", "))),
            text("web", c.t("Site dos convites (https)", "Invite site (https)")), text("relay", c.t("URL pública do relay", "Public relay URL")),
            text("aux_relay", c.t("Relay de apoio (CGNAT): publico ou URL", "Helper relay (CGNAT): publico or URL")),
            num("port", c.t("Porta do servidor (UDP)", "Server port (UDP)")), num("relay_port", c.t("Porta do relay (TCP)", "Relay port (TCP)")),
            num("web_port", c.t("Porta da página (TCP)", "Page port (TCP)")), num("max_users", c.t("Máximo de usuários", "Max users")),
            num("max_networks", c.t("Máximo de redes", "Max networks")), num("relay_kbps", c.t("Relay por membro (KB/s)", "Relay per member (KB/s)")),
            flag("relay_open", c.t("Relay aberto a todos", "Relay open to everyone")),
        ]
        nav.form = Form_(title: c.t("Configurações do servidor", "Server settings"),
            text: c.t("Portas, relay de apoio e limite de banda valem ao reiniciar o servidor.", "Ports, helper relay and bandwidth limit apply after restarting the server."),
            fields: fields.map(\.1)) { v in
            var out = s.dict
            for (i, (k, _)) in fields.enumerated() {
                let x = v[i].trimmingCharacters(in: .whitespaces)
                switch k {
                case "public", "admins_create", "relay_open": out[k] = x == "0"
                case "addrs": out[k] = x.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
                case "web", "relay", "aux_relay": out[k] = x.isEmpty ? NSNull() : x as Any
                case "name", "description": out[k] = v[i]
                default:
                    guard let n = Int(x), n >= 0 else { throw MalhaError(c.t("Confira os campos numéricos.", "Check the numeric fields.")) }
                    out[k] = n
                }
            }
            _ = try await c.hub(id, ["SetSettings": out])
        }
    }
}

/// Uma rede de servidor, com o que o papel da pessoa permite.
struct HubNetworkPage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme
    let server: String
    let id: String
    @State private var tab = 0
    @State private var data = J(nil)
    /// Visão de administrador do servidor, para redes em que ele não está.
    @State private var outside = J(nil)

    private var joined: J? { client.networks.first { $0["id"].str == id && $0["server"].str == server } }
    private var admin: Bool { joined.map { $0["admin"].bool } ?? !outside.isNull }
    private var owner: Bool { joined?["owner"].bool == true || !outside.isNull }

    var body: some View {
        let c = client
        let n = joined ?? outside
        Page(th, n["name"].str) {
            if !n["description"].str.isEmpty { Text(n["description"].str).font(th.font(14)).foregroundColor(th.dim) }
            if joined != nil {
                Text(c.t("Seu IP: ", "Your IP: ") + n["ip"].str + "  ·  " + c.role(n["role"].str)).font(th.font(14)).foregroundColor(th.dim)
            }
            if !n.isNull { Buttons(th, acts(n)) }
            Picker("", selection: $tab) {
                Text(c.t("Membros", "Members")).tag(0)
                Text(c.t("Convites", "Invites")).tag(1)
                if admin || owner {
                    Text(c.t("Pedidos", "Requests") + (n["pending"].int > 0 ? " ●" : "")).tag(2)
                    Text(c.t("Banidos", "Banned")).tag(3)
                }
            }
            .pickerStyle(.segmented)
            switch tab {
            case 0: Card(th) { MemberList(th: th, tag: n["tag"].str, members: n["members"].arr) }
            case 1:
                if owner || admin, data.arr.contains(where: { $0["state"].str == "Active" }) {
                    let s = c.t("Revogar todos", "Revoke all")
                    Buttons(th, [Act(s) { nav.confirm("\(s)?", s) { try await act("InviteRevoke", ["invite": NSNull()]) } }])
                }
                empty(c.t("Nenhum convite.", "No invites."))
                ForEach(data.arr.indices, id: \.self) { invite(data.arr[$0]) }
            default:
                empty(c.t("Ninguém aqui.", "Nobody here."))
                ForEach(data.arr.indices, id: \.self) { person(data.arr[$0]) }
            }
        }
        .task(id: tab) {
            data = J(nil)
            let (request, kind) = [("", ""), ("Invites", "Invites"), ("Pending", "Bans"), ("Bans", "Bans")][tab]
            if !request.isEmpty { await watch(c, server, [request: ["network": id]], kind) { data = $0 } }
        }
        .task {
            guard c.servers.first(where: { $0["id"].str == server })?["admin"].bool == true else { return }
            await watch(c, server, "Networks", "Networks") { r in outside = r.arr.first { $0["id"].str == id } ?? J(nil) }
        }
    }

    @ViewBuilder private func empty(_ s: String) -> some View {
        if !data.isNull && data.arr.isEmpty { Text(s).font(th.font(14)).foregroundColor(th.dim) }
    }

    private func act(_ request: String, _ args: [String: Any] = [:]) async throws {
        _ = try await client.hub(server, [request: args.merging(["network": id]) { a, _ in a }])
        // A próxima busca demora até 3 s; esta mostra o resultado já.
        let (r, kind) = [("", ""), ("Invites", "Invites"), ("Pending", "Bans"), ("Bans", "Bans")][tab]
        if !r.isEmpty, let v = try? await client.hub(server, [r: ["network": id]]) { data = v[kind] }
    }

    private func acts(_ n: J) -> [Act] {
        let c = client
        let name = n["name"].str
        var list: [Act] = []
        if n["can_invite"].bool || owner { list.append(Act(c.t("Convidar", "Invite")) { newInvite(n) }) }
        if joined != nil { list.append(Act(c.t("Chat da rede", "Network chat")) { nav.go(.chat("n:" + n["tag"].str)) }) }
        if admin || owner {
            list.append(Act(c.t("Editar", "Edit")) {
                nav.form = Form_(title: c.t("Editar rede", "Edit network"), fields: [
                    .text(c.t("Nome", "Name"), name), .text(c.t("Descrição", "Description"), n["description"].str),
                    .choice(c.t("Quem pode convidar", "Who can invite"), roles.map(c.role), roles.firstIndex(of: n["invite_role"].str) ?? 0),
                    .text(c.t("Máximo de membros", "Max members"), "\(n["max_members"].int)"),
                ]) { v in
                    guard let max = try c.number(v[3]) as? Int else { throw MalhaError(c.t("Número inválido.", "Invalid number.")) }
                    try await act("Edit", ["name": v[0], "description": v[1], "invite_role": roles[Int(v[2])!], "max_members": max])
                }
            })
        }
        let (leave, delete) = (c.t("Sair da rede", "Leave network"), c.t("Excluir rede", "Delete network"))
        if joined != nil { list.append(Act(leave) { nav.confirm("\(leave): \(name)?", leave) { try await act("Leave"); nav.back() } }) }
        if owner {
            list.append(Act(delete) {
                nav.confirm("\(delete): \(name)? " + c.t("Todos os membros perdem o acesso.", "Every member loses access."), delete) {
                    try await act("Delete")
                    nav.back()
                }
            })
        }
        return list
    }

    private func newInvite(_ n: J) {
        let c = client
        // Ninguém convida para um papel acima do seu.
        let mine = owner ? 2 : roles.firstIndex(of: n["role"].str) ?? 0
        let allowed = Array(roles.prefix(mine + 1))
        nav.form = Form_(title: c.t("Novo convite", "New invite"),
            text: c.t("Deixe a validade ou os usos em branco para não ter limite.", "Leave expiry or uses empty for no limit."), fields: [
                .text(c.t("Validade (30m, 12h, 7d)", "Expiry (30m, 12h, 7d)"), "7d"), .text(c.t("Máximo de usos", "Max uses")),
                .text(c.t("Senha (opcional)", "Password (optional)"), secret: true),
                .choice(c.t("Aprovar cada entrada", "Approve each entry"), [c.t("Não", "No"), c.t("Sim", "Yes")]),
                .choice(c.t("Entra como", "Joins as"), allowed.map(c.role)),
            ]) { v in
            let args: [String: Any] = [
                "server": server, "network": id, "validity": v[0], "max_uses": try c.number(v[1]), "password": v[2],
                "approval": v[3] == "1", "role": allowed[Int(v[4])!],
            ]
            let r = try await c.ask("invite", args)
            nav.go(.shown(link: r["web"].text ?? r["link"].str, rows: r["qr"].arr.map(\.str)))
        }
    }

    private func invite(_ i: J) -> some View {
        let c = client
        let states = [
            "Active": (c.t("Ativo", "Active"), th.status), "Expired": (c.t("Expirado", "Expired"), th.dim),
            "Exhausted": (c.t("Esgotado", "Used up"), th.dim), "Revoked": (c.t("Revogado", "Revoked"), th.off),
        ]
        let (state, color) = states[i["state"].str] ?? ("", th.dim)
        let key = i["id"].str
        let max = i["max_uses"].isNull ? "∞" : "\(i["max_uses"].int)"
        var info = c.role(i["role"].str) + " · \(i["uses"].int)/\(max) " + c.t("usos", "uses") + " · "
        info += i["expires"].isNull ? c.t("não expira", "never expires") : c.t("até ", "until ") + date(i["expires"])
        if i["password"].bool { info += c.t(" · com senha", " · password") }
        if i["approval"].bool { info += c.t(" · com aprovação", " · approval") }
        return Card(th) {
            Text(key + " · " + state).font(th.font(15, bold: true)).foregroundColor(color)
            Text(c.t("por ", "by ") + i["creator_name"].str + " · " + date(i["created"])).font(th.font(13)).foregroundColor(th.dim)
            Text(info).font(th.font(13)).foregroundColor(th.dim)
            if !i["joined"].arr.isEmpty {
                Text(c.t("Entraram: ", "Joined: ") + i["joined"].arr.map(\.str).joined(separator: ", ")).font(th.font(13)).foregroundColor(th.dim)
            }
            if i["state"].str != "Revoked" {
                Buttons(th, [
                    Act(c.t("Editar", "Edit")) {
                        nav.form = Form_(title: c.t("Editar convite", "Edit invite"),
                            text: c.t("A validade conta a partir de agora, em horas. Em branco, não há limite.", "Expiry counts from now, in hours. Empty means no limit."),
                            fields: [.text(c.t("Validade em horas", "Expiry in hours")),
                                .text(c.t("Máximo de usos", "Max uses"), i["max_uses"].isNull ? "" : max)]) { v in
                            let hours = try c.number(v[0])
                            let ttl: Any = (hours as? Int).map { $0 * 3600 as Any } ?? NSNull()
                            try await act("InviteEdit", ["invite": key, "ttl": ttl, "max_uses": try c.number(v[1])])
                        }
                    },
                    Act(c.t("Revogar", "Revoke")) { nav.run { try await act("InviteRevoke", ["invite": key]) } },
                ])
            }
        }
    }

    /// Pedidos de entrada e banidos chegam no mesmo formato.
    private func person(_ p: J) -> some View {
        let c = client
        let who = p["id"].str
        func decide(_ yes: Bool) { nav.run { try await act("Decide", ["id": who, "accept": yes]) } }
        return Card(th) {
            Text(p["name"].str).font(th.font(16, bold: true)).foregroundColor(th.text)
            Text(short(who) + " · " + date(p["at"])).font(th.font(13)).foregroundColor(th.dim)
            Buttons(th, tab == 2
                ? [Act(c.t("Aprovar", "Approve")) { decide(true) }, Act(c.t("Recusar", "Decline")) { decide(false) }]
                : [Act(c.t("Perdoar", "Unban")) { nav.run { try await act("Member", ["id": who, "action": "Unban"]) } }])
        }
    }
}
