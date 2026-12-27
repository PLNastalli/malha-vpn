import SwiftUI

func bytes(_ j: J) -> String { ByteCountFormatter.string(fromByteCount: Int64(j.int), countStyle: .binary) }
func date(_ j: J) -> String { Date(timeIntervalSince1970: j.dbl).formatted(date: .numeric, time: .shortened) }
func short(_ id: String) -> String { String(id.prefix(24)) }
let roles = ["Member", "Admin", "Owner"]

extension Client {
    func role(_ r: String) -> String {
        r == "Owner" ? t("Dono", "Owner") : r == "Admin" ? t("Administrador", "Administrator") : t("Membro", "Member")
    }
    /// Número positivo, ou nada se estiver em branco.
    func number(_ s: String) throws -> Any {
        let s = s.trimmingCharacters(in: .whitespaces)
        if s.isEmpty { return NSNull() }
        guard let n = Int(s), n > 0 else { throw MalhaError(t("Número inválido.", "Invalid number.")) }
        return n
    }
}

struct HomePage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme

    var body: some View {
        let v = client.view
        Page(th, th.title) {
            Card(th) {
                HStack(spacing: 16) {
                    knob
                    VStack(alignment: .leading, spacing: 6) {
                        Text(v["name"].str).font(th.font(19, bold: true)).foregroundColor(th.accent)
                        if th.show("ip") {
                            Text(v["ip"].str).font(th.font(16, bold: true)).foregroundColor(th.text).textSelection(.enabled)
                        }
                        Text(state.0).font(th.font(13, bold: true)).foregroundColor(.white)
                            .padding(.horizontal, 12).padding(.vertical, 3).background(Capsule().fill(state.1))
                    }
                    Spacer()
                }
                if let n = v["notice"].text { Text(n).font(th.font(14)).foregroundColor(th.warn) }
                if let e = v["error"].text { Text(e).font(th.font(14)).foregroundColor(th.off) }
                if !v["radmin"].isNull {
                    Text("Radmin: " + (v["radmin"]["error"].text ?? v["radmin"]["ip"].str)).font(th.font(13)).foregroundColor(th.dim)
                }
            }
            Buttons(th, [
                Act(client.t("Usar convite", "Use invite")) { nav.go(.invite("")) },
                Act(client.t("Ler QR Code", "Scan QR code")) { nav.scanning = true },
                Act(client.t("Criar rede", "Create network")) { add(true) },
                Act(client.t("Conectar à rede", "Join network")) { add(false) },
            ])
            if client.networks.isEmpty {
                Text(client.t("Você ainda não está em nenhuma rede.", "You are not in any network yet.")).font(th.font(14)).foregroundColor(th.dim)
            }
            // Uma coluna no iPhone, várias no iPad.
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 320), alignment: .top)], spacing: max(th.gap, 6)) {
                ForEach(client.networks.indices, id: \.self) { network(client.networks[$0]) }
            }
        }
    }

    private var state: (String, Color) {
        if client.view["power"].bool && client.view["online"].bool && client.on { return ("Online", th.status) }
        return client.on ? (client.t("Conectando…", "Connecting…"), th.warn) : ("Offline", th.off)
    }

    private var knob: some View {
        Button { nav.run { try await client.power(!client.on) } } label: {
            Text(client.on ? "ON" : "OFF").font(th.font(18, bold: true)).foregroundColor(.white)
                .frame(width: 84, height: 84)
                .background(Circle().fill(client.status == .connected ? th.power : client.on ? th.warn : th.off))
                .overlay(Circle().stroke(th.ring, lineWidth: 5))
        }
        .animation(.easeInOut(duration: 0.3), value: client.status)
        .accessibilityLabel(client.on ? client.t("Desligar a VPN", "Turn the VPN off") : client.t("Ligar a VPN", "Turn the VPN on"))
    }

    private func add(_ create: Bool) {
        let c = client
        let title = create ? c.t("Criar rede", "Create network") : c.t("Conectar à rede", "Join network")
        let text = (create
            ? c.t("Use uma senha longa: quem descobrir entra na rede.", "Use a long password: anyone who guesses it can join.")
            : c.t("Use o mesmo nome e a mesma senha de quem criou a rede.", "Use the same name and password as the network creator."))
            + c.t(" O tipo Radmin usa os servidores do Radmin VPN por um cliente não oficial.", " The Radmin type uses the Radmin VPN servers through an unofficial client.")
        nav.form = Form_(title: title, text: text, fields: [
            .text(c.t("Nome da rede", "Network name")), .text(c.t("Senha", "Password"), secret: true),
            .choice(c.t("Tipo", "Type"), ["P2P", "Radmin"]),
        ]) { v in
            if v[2] == "1" {
                let who = ["name": v[0].trimmingCharacters(in: .whitespaces), "password": v[1]]
                try await c.ask("radmin_net", ["request": [create ? "Create" : "Join": who]])
            } else {
                try await c.network(v[0], v[1], create: create)
            }
        }
    }

    private func network(_ n: J) -> some View {
        let members = n["members"].arr
        let on = n["enabled"].bool
        let kind: String
        switch n["kind"].str {
        case "server": kind = n["server_online"].bool ? client.t("servidor", "server") : client.t("servidor fora do ar", "server offline")
        case "radmin": kind = "Radmin"
        default: kind = on ? "" : client.t("desativada", "disabled")
        }
        return Card(th) {
            Button {
                nav.go(n["kind"].str == "server" ? .hub(n["server"].str, n["id"].str) : .network(n["tag"].str))
            } label: {
                HStack {
                    Text(n["name"].str).font(th.font(17, bold: true)).foregroundColor(on ? th.text : th.dim)
                    Spacer()
                    Text("\(kind)  \(members.filter { $0["online"].bool }.count)/\(members.count)").font(th.font(14)).foregroundColor(th.dim)
                    Image(systemName: "chevron.right").foregroundColor(th.dim)
                }
                .frame(minHeight: 40)
            }
            MemberList(th: th, tag: n["tag"].str, members: members.filter { th.show("offline") || $0["online"].bool })
        }
    }
}

struct MemberList: View {
    @EnvironmentObject var nav: Nav
    let th: Theme
    let tag: String
    let members: [J]
    var body: some View {
        let sorted = members.sorted {
            let (a, b) = ($0["online"].bool, $1["online"].bool)
            return a != b ? a : $0["name"].str.lowercased() < $1["name"].str.lowercased()
        }
        ForEach(sorted.indices, id: \.self) { i in
            let m = sorted[i]
            let online = m["online"].bool
            Button { nav.go(.member(tag, m["id"].str)) } label: {
                HStack {
                    if th.show("signal") {
                        Circle().fill(m["link"].str == "direct" ? th.status : m["link"].str == "relay" ? th.warn : th.dim).frame(width: 9, height: 9)
                    }
                    Text(m["name"].str + (m["owner"].bool && th.show("star") ? " ★" : "")).foregroundColor(online ? th.text : th.dim)
                    Spacer()
                    if online && !m["ping"].isNull { Text("\(m["ping"].int) ms").foregroundColor(th.dim) }
                    if th.show("member_ip") { Text(m["ip"].str).foregroundColor(online ? th.text : th.dim) }
                }
                .font(th.font(15))
                .frame(minHeight: 36)
            }
        }
    }
}

struct MemberPage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme
    let tag: String
    let id: String

    var body: some View {
        let n = client.networks.first { $0["tag"].str == tag } ?? J(nil)
        let m = n["members"].arr.first { $0["id"].str == id } ?? J(nil)
        let link = m["link"].str
        Page(th, m["name"].str) {
            Card(th) {
                Pair(th, "IPv4", m["ip"].str)
                Pair(th, "Status", m["online"].bool ? "Online" : "Offline")
                if m["online"].bool {
                    Pair(th, client.t("Canal", "Channel"), link == "direct" ? client.t("Direto", "Direct") : link == "relay" ? client.t("Por relay", "Relayed") : "—")
                    if !m["ping"].isNull { Pair(th, "Ping", "\(m["ping"].int) ms") }
                    if !m["loss"].isNull { Pair(th, client.t("Perda", "Loss"), String(format: "%.1f %%", m["loss"].dbl)) }
                    if !m["rx"].isNull { Pair(th, client.t("Recebido / enviado", "Received / sent"), bytes(m["rx"]) + " / " + bytes(m["tx"])) }
                }
                if let r = m["role"].text { Pair(th, client.t("Função", "Role"), client.role(r)) }
                Pair(th, "ID", short(id))
            }
            Buttons(th, acts(n, m))
        }
    }

    private func acts(_ n: J, _ m: J) -> [Act] {
        let c = client
        let name = m["name"].str
        var list = [Act(c.t("Copiar IP", "Copy IP")) { UIPasteboard.general.string = m["ip"].str }]
        if n["kind"].str != "radmin" { list.append(Act(c.t("Mensagem", "Message")) { nav.go(.chat("p:" + id)) }) }
        let kick = c.t("Expulsar", "Kick")
        switch n["kind"].str {
        case "p2p":
            if n["owner"].bool {
                list.append(Act(kick) { nav.confirm("\(kick) \(name)?", kick) { try await c.ask("kick", ["tag": tag, "id": id]) } })
            }
            if !m["online"].bool {
                list.append(Act(c.t("Tirar da lista", "Remove from list")) {
                    nav.run { try await c.ask("forget", ["tag": tag, "id": id]); nav.back() }
                })
            }
        case "radmin":
            if n["owner"].bool {
                list.append(Act(kick) {
                    nav.confirm("\(kick) \(name)?", kick) {
                        try await c.ask("radmin_net", ["request": ["Kick": ["network": tag, "member": id]]])
                    }
                })
            }
        default:
            guard n["owner"].bool || (n["admin"].bool && m["role"].str == "Member") else { break }
            func act(_ a: Any) async throws {
                _ = try await c.hub(n["server"].str, ["Member": ["network": n["id"].str, "id": id, "action": a]])
            }
            let out = m["suspended"].bool
            let ban = c.t("Banir", "Ban")
            list += [
                Act(out ? c.t("Liberar", "Restore") : c.t("Suspender", "Suspend")) { nav.run { try await act(["Suspend": !out]) } },
                Act(kick) { nav.confirm("\(kick) \(name)?", kick) { try await act("Kick") } },
                Act(ban) { nav.confirm("\(ban) \(name)?", ban) { try await act("Ban") } },
                Act(c.t("Mudar IP", "Change IP")) {
                    nav.form = Form_(title: c.t("Mudar IP", "Change IP"), fields: [.text("IPv4", m["ip"].str)]) { v in
                        try await act(["Ip": v[0].trimmingCharacters(in: .whitespaces)])
                    }
                },
            ]
            if n["owner"].bool {
                list.append(Act(c.t("Mudar função", "Change role")) {
                    nav.form = Form_(title: c.t("Mudar função", "Change role"), fields: [
                        .choice(c.t("Função", "Role"), roles.map(c.role), roles.firstIndex(of: m["role"].str) ?? 0),
                    ]) { v in try await act(["Role": roles[Int(v[0])!]]) }
                })
            }
        }
        return list
    }
}

/// Rede P2P ou Radmin.
struct NetworkPage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme
    let tag: String

    var body: some View {
        let n = client.networks.first { $0["tag"].str == tag } ?? J(nil)
        Page(th, n["name"].str) {
            if n.isNull {
                Text(client.t("Você não está mais nesta rede.", "You are no longer in this network.")).foregroundColor(th.dim)
            } else {
                Buttons(th, acts(n))
                Card(th) { MemberList(th: th, tag: tag, members: n["members"].arr) }
                if n["kind"].str == "p2p" {
                    Text(client.t("Redes com senha não têm convites: sem servidor, não há quem os valide ou revogue.",
                        "Password networks have no invites: without a server, nobody can validate or revoke them.")).font(th.font(13)).foregroundColor(th.dim)
                }
            }
        }
    }

    private func acts(_ n: J) -> [Act] {
        let c = client
        let name = n["name"].str
        let (leave, delete) = (c.t("Sair da rede", "Leave network"), c.t("Excluir rede", "Delete network"))
        func ask(_ s: String, _ cmd: String, _ args: Any, _ more: String = "") -> Act {
            Act(s) { nav.confirm("\(s): \(name)? \(more)", s) { try await c.ask(cmd, args); nav.back() } }
        }
        if n["kind"].str == "radmin" {
            return [ask(leave, "radmin_net", ["request": ["Leave": tag]])]
                + (n["owner"].bool ? [ask(delete, "radmin_net", ["request": ["Delete": tag]])] : [])
        }
        let arg = ["tag": tag]
        let on = n["enabled"].bool
        var list = [
            Act(c.t("Chat da rede", "Network chat")) { nav.go(.chat("n:" + tag)) },
            Act(on ? c.t("Desativar", "Disable") : c.t("Ativar", "Enable")) { nav.run { try await c.ask("toggle", arg) } },
        ]
        guard n["owner"].bool else { return list + [ask(leave, "leave", arg)] }
        let closed = n["closed"].bool
        list.append(Act(closed ? c.t("Permitir novos", "Allow new members") : c.t("Impedir novos", "Block new members")) {
            nav.run { try await c.ask("close", ["tag": tag, "closed": !closed]) }
        })
        if n["banned"].int > 0 {
            list.append(Act(c.t("Readmitir expulsos", "Readmit removed")) { nav.run { try await c.ask("readmit", arg) } })
        }
        return list + [ask(delete, "delete", arg, c.t("Todos os membros perdem o acesso.", "Every member loses access."))]
    }
}

struct InvitePage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme
    @State var link: String
    @State private var preview: J?
    @State private var password = ""
    @State private var error: String?
    @State private var busy = false

    var body: some View {
        let c = client
        Page(th, c.t("Usar convite", "Use invite")) {
            Text(c.t("O convite só é usado depois que você confirmar. Nada se conecta sozinho.",
                "The invite is only used after you confirm. Nothing connects by itself.")).font(th.font(14)).foregroundColor(th.dim)
            TextField(c.t("Link do convite", "Invite link"), text: $link).modifier(Plain(th: th))
                .onChange(of: link) { _ in preview = nil }
            if let e = error { Text(e).font(th.font(15)).foregroundColor(th.off) }
            if let p = preview {
                let v = p["preview"]
                Card(th) {
                    Text(v["network"].str).font(th.font(22, bold: true)).foregroundColor(th.text)
                    if !v["description"].str.isEmpty { Text(v["description"].str).font(th.font(15)).foregroundColor(th.dim) }
                    Pair(th, c.t("Membros", "Members"), "\(v["members"].int) (\(v["online"].int) online)")
                    Pair(th, c.t("Você entra como", "You join as"), c.role(v["role"].str))
                    if !v["expires"].isNull { Pair(th, c.t("Vale até", "Valid until"), date(v["expires"])) }
                    Pair(th, c.t("Servidor", "Server"), v["server"]["name"].str)
                    Pair(th, c.t("Identidade", "Identity"), p["fingerprint"].str)
                    if v["approval"].bool {
                        Text(c.t("Um administrador precisa aprovar sua entrada.", "An administrator must approve you.")).font(th.font(14)).foregroundColor(th.dim)
                    }
                }
                if !p["known"].bool {
                    Text(c.t("Você ainda não usa este servidor. Continue só se confia em quem mandou o convite: ele verá seu IP e coordenará seus acessos.",
                        "You don't use this server yet. Continue only if you trust whoever sent the invite: it will see your IP and coordinate your access."))
                        .font(th.font(14)).foregroundColor(th.warn)
                }
                if v["password"].bool { SecureField(c.t("Senha do convite", "Invite password"), text: $password).modifier(Plain(th: th)) }
                Button(p["known"].bool ? c.t("Entrar na rede", "Join network") : c.t("Confiar e entrar", "Trust and join"), action: join)
                    .buttonStyle(Fill(th: th, primary: true)).disabled(busy)
            } else {
                Button(c.t("Ver convite", "View invite"), action: check).buttonStyle(Fill(th: th, primary: true)).disabled(busy || link.isEmpty)
                Button(c.t("Ler QR Code", "Scan QR code")) { nav.scanning = true }.buttonStyle(Fill(th: th))
            }
            if busy { ProgressView().frame(maxWidth: .infinity) }
        }
    }

    private func work(_ f: @escaping @MainActor () async throws -> Void) {
        busy = true
        error = nil
        Task {
            do { try await f() } catch { self.error = error.localizedDescription }
            busy = false
        }
    }

    private func check() { work { preview = try await client.ask("preview", ["link": link]) } }

    private func join() {
        work {
            let r = try await client.ask("redeem", ["link": link, "password": password])
            nav.back()
            nav.notice = r["pending"].bool ? client.t("Pedido enviado. Um administrador precisa aprovar.", "Request sent. An administrator must approve it.")
                : client.on ? client.t("Você entrou na rede.", "You joined the network.")
                : client.t("Você entrou na rede. Ligue a VPN para se conectar.", "You joined the network. Turn the VPN on to connect.")
        }
    }
}

/// O link aparece só aqui: o servidor guarda apenas o hash.
struct ShownPage: View {
    @EnvironmentObject var client: Client
    let th: Theme
    let link: String
    let rows: [String]
    var body: some View {
        Page(th, client.t("Convite pronto", "Invite ready")) {
            Text(client.t("Mostre o QR Code ou envie o link. Ele não aparece de novo.", "Show the QR code or send the link. It is not shown again."))
                .font(th.font(14)).foregroundColor(th.dim)
            Image(uiImage: qrImage(rows)).interpolation(.none).resizable().scaledToFit().frame(maxWidth: 300).frame(maxWidth: .infinity)
                .accessibilityLabel(client.t("QR Code do convite", "Invite QR code"))
            Text(link).font(th.font(13)).foregroundColor(th.dim).textSelection(.enabled)
            ShareLink(item: link) { Text(client.t("Compartilhar", "Share")) }.buttonStyle(Fill(th: th, primary: true))
            Button(client.t("Copiar", "Copy")) { UIPasteboard.general.string = link }.buttonStyle(Fill(th: th))
        }
    }
}

// ---- chat

extension Client {
    func chatName(_ k: String) -> String {
        let id = String(k.dropFirst(2))
        if k.hasPrefix("n:") { return "# " + (networks.first { $0["tag"].str == id }?["name"].str ?? "?") }
        return networks.flatMap { $0["members"].arr }.first { $0["id"].str == id }?["name"].str ?? chats[k]?.last { !$0.mine }?.name ?? "?"
    }
}

struct ChatsPage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme

    private var keys: [String] {
        let nets = client.networks.filter { $0["kind"].str != "radmin" }
        let all = nets.map { "n:" + $0["tag"].str }
            + nets.flatMap { $0["members"].arr }.filter { $0["online"].bool }.map { "p:" + $0["id"].str } + client.chats.keys.sorted()
        var seen = Set<String>()
        return all.filter { seen.insert($0).inserted }
    }

    var body: some View {
        Page(th, "Chat") {
            if keys.isEmpty { Text(client.t("Entre numa rede para conversar.", "Join a network to chat.")).font(th.font(14)).foregroundColor(th.dim) }
            ForEach(keys, id: \.self) { k in
                Button { nav.go(.chat(k)) } label: {
                    Card(th) {
                        Text(client.chatName(k) + (client.unread.contains(k) ? "  ●" : "")).font(th.font(16, bold: true))
                            .foregroundColor(client.unread.contains(k) ? th.warn : th.text)
                        if let m = client.chats[k]?.last { Text(m.text).lineLimit(1).font(th.font(13)).foregroundColor(th.dim) }
                    }
                }
            }
        }
    }
}

struct ChatPage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme
    let key: String
    @State private var text = ""

    var body: some View {
        let log = client.chats[key] ?? []
        ScrollViewReader { reader in
            ScrollView {
                LazyVStack(spacing: 6) { ForEach(log) { bubble($0) } }.padding(12)
            }
            .onChange(of: log.last?.id) { id in withAnimation { reader.scrollTo(id, anchor: .bottom) } }
        }
        .safeAreaInset(edge: .bottom) {
            HStack {
                TextField(client.t("Escreva uma mensagem", "Write a message"), text: $text).modifier(Plain(th: th)).onSubmit(send)
                Button(action: send) { Image(systemName: "paperplane.fill").frame(width: 44, height: 44) }
                    .accessibilityLabel(client.t("Enviar", "Send"))
            }
            .padding(8).background(th.bg)
        }
        .background(th.bg.ignoresSafeArea())
        .navigationTitle(client.chatName(key))
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { client.reading = key; client.unread.remove(key) }
        .onDisappear { if client.reading == key { client.reading = nil } }
    }

    private func bubble(_ m: Message) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            if !m.mine { Text(m.name).font(th.font(12, bold: true)).foregroundColor(th.accent) }
            Text(m.text).font(th.font(15)).foregroundColor(m.mine ? th.buttonText : th.text).textSelection(.enabled)
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 12).fill(m.mine ? th.button : th.card))
        .frame(maxWidth: .infinity, alignment: m.mine ? .trailing : .leading)
    }

    private func send() {
        let s = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !s.isEmpty { nav.run { try await client.say(key, s); text = "" } }
    }
}
