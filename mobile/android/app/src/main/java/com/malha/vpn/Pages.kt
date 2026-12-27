package com.malha.vpn

import android.animation.ObjectAnimator
import android.animation.PropertyValuesHolder
import android.content.Intent
import android.view.Gravity
import android.view.View
import android.widget.CheckBox
import android.widget.ImageView
import android.widget.LinearLayout
import org.json.JSONArray
import org.json.JSONObject
import java.text.DateFormat
import java.util.Date

private fun t(pt: String, en: String) = Client.t(pt, en)
private fun date(s: Long): String =
    DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(s * 1000))
private fun bytes(n: Long) = when {
    n < 1024 -> "$n B"
    n < 1 shl 20 -> "%.1f KB".format(n / 1024.0)
    n < 1 shl 30 -> "%.1f MB".format(n / 1048576.0)
    else -> "%.2f GB".format(n / 1073741824.0)
}
private fun role(r: String?) = when (r) {
    "Owner" -> t("Dono", "Owner")
    "Admin" -> t("Administrador", "Administrator")
    else -> t("Membro", "Member")
}
private val ROLES = listOf("Member", "Admin", "Owner")
private fun short(id: String) = id.take(24).chunked(4).joinToString(" ")

// ---- redes

class Home : Page() {
    override fun title() = Theme(Client.view.optJSONObject("look")).let { "${it.title} ${it.subtitle}".trim() }

    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val v = Client.view
        card(box) {
            val r = row()
            r.addView(knob(a), LinearLayout.LayoutParams(dp(92), dp(92)).apply { marginEnd = dp(14) })
            val info = column()
            info.line(v.optString("name"), 19, th.accent, true)
            if (th.showIp) info.line(v.optString("ip"), 16, th.text, true).setOnClickListener { copy(v.optString("ip")) }
            val (s, color) = when {
                Client.power && v.optBoolean("online") -> "Online" to th.status
                Client.wanted -> t("Conectando…", "Connecting…") to th.warn
                else -> "Offline" to th.off
            }
            info.addView(label(s, 13, -1, true).apply {
                background = box(color, 20); setPadding(dp(12), dp(3), dp(12), dp(3))
            }, lp(-2))
            r.addView(info, lp(weight = 1f))
            addView(r)
            v.text("notice")?.let { line(it, 14, th.warn) }
            v.text("error")?.let { line(it, 14, th.off) }
            v.optJSONObject("radmin")?.let {
                line("Radmin: " + (it.text("error") ?: it.optString("ip").ifEmpty { t("conectando…", "connecting…") }), 13, th.dim)
            }
        }
        box.buttons(
            t("Usar convite", "Use invite") to { a.go(InvitePage("")) },
            t("Ler QR Code", "Scan QR code") to { a.scan() },
            t("Criar rede", "Create network") to { add(true) },
            t("Conectar à rede", "Join network") to { add(false) },
        )
        if (Client.networks.isEmpty()) box.line(t("Você ainda não está em nenhuma rede.", "You are not in any network yet."), 14, th.dim)
        Client.networks.forEach { network(box, it, a) }
    }

    private fun Ui.knob(a: MainActivity): View = label(if (Client.power) "ON" else "OFF", 18, -1, true).apply {
        gravity = Gravity.CENTER
        val color = if (Client.power) th.power else if (Client.wanted) th.warn else th.off
        background = box(color, 60).apply { setStroke(dp(5), th.ring) }
        contentDescription = if (Client.power) t("Desligar a VPN", "Turn the VPN off") else t("Ligar a VPN", "Turn the VPN on")
        isFocusable = true
        setOnClickListener { a.power(!Client.wanted) }
        if (Client.wanted && !Client.view.optBoolean("online")) {
            val pulse = ObjectAnimator.ofPropertyValuesHolder(this, PropertyValuesHolder.ofFloat(View.ALPHA, 1f, .55f))
            pulse.duration = 700
            pulse.repeatCount = ObjectAnimator.INFINITE
            pulse.repeatMode = ObjectAnimator.REVERSE
            pulse.start()
            // Sem isto a animação seguiria viva depois de a tela ser redesenhada.
            addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
                override fun onViewAttachedToWindow(v: View) = Unit
                override fun onViewDetachedFromWindow(v: View) = pulse.cancel()
            })
        }
    }

    private fun Ui.add(create: Boolean) {
        val fields = mutableListOf<Field>(
            Field.Text(t("Nome da rede", "Network name")),
            Field.Text(t("Senha", "Password"), secret = true),
            Field.Choice(t("Tipo de rede", "Network type"), listOf(t("P2P (padrão)", "P2P (default)"), "Radmin")),
        )
        val text = if (create) {
            t("Use uma senha longa: quem descobrir entra na rede.", "Use a long password: anyone who guesses it can join.")
        } else {
            t("Use o mesmo nome e a mesma senha de quem criou a rede.", "Use the same name and password as the network creator.")
        } + t(" O tipo Radmin usa os servidores do Radmin VPN por um cliente não oficial.",
            " The Radmin type uses the Radmin VPN servers through an unofficial client.")
        form(if (create) t("Criar rede", "Create network") else t("Conectar à rede", "Join network"), text, fields) { v, done ->
            val who = obj("name" to v[0].trim(), "password" to v[1])
            if (v[2] == "1") Client.ask("radmin_net", obj("request" to obj((if (create) "Create" else "Join") to who)), done)
            else Client.ask(if (create) "create" else "join", who, done)
        }
    }

    private fun Ui.network(parent: LinearLayout, n: JSONObject, a: MainActivity) = card(parent) {
        val on = n.optBoolean("enabled")
        val members = n.optJSONArray("members").objects()
        val head = row()
        head.addView(label(n.optString("name"), 17, if (on) th.text else th.dim, true), lp(weight = 1f))
        val kind = when (n.optString("kind")) {
            "server" -> if (n.optBoolean("server_online")) t("servidor", "server") else t("servidor fora do ar", "server offline")
            "radmin" -> "Radmin"
            else -> if (!on) t("desativada", "disabled") else ""
        }
        head.addView(label("$kind  ${members.count { it.optBoolean("online") }}/${members.size}  ⋮", 14, th.dim))
        head.minimumHeight = dp(44)
        head.setOnClickListener { a.go(NetworkPage(n.optString("tag"))) }
        addView(head)
        members.sortedWith(compareBy({ !it.optBoolean("online") }, { it.optString("name").lowercase() }))
            .filter { th.showOffline || it.optBoolean("online") }
            .forEach { m -> member(this, m, n, a) }
    }
}

fun Ui.member(parent: LinearLayout, m: JSONObject, n: JSONObject, a: MainActivity) {
    val online = m.optBoolean("online")
    val r = row().apply { minimumHeight = dp(40) }
    if (th.showSignal) {
        val color = when (m.optString("link")) { "direct" -> th.status; "relay" -> th.warn; else -> th.dim }
        r.addView(View(c).apply { background = box(color, 5) }, LinearLayout.LayoutParams(dp(10), dp(10)).apply { marginEnd = dp(10) })
    }
    val star = if (m.optBoolean("owner") && th.showStar) " ★" else ""
    r.addView(label(m.optString("name") + star, 15, if (online) th.text else th.dim), lp(weight = 1f))
    if (online && !m.isNull("ping")) r.addView(label("${m.optInt("ping")} ms  ", 13, th.dim))
    if (th.showMemberIp) r.addView(label(m.optString("ip"), 14, if (online) th.text else th.dim))
    r.setOnClickListener { a.go(MemberPage(n.optString("tag"), m.optString("id"))) }
    parent.addView(r)
}

class MemberPage(private val netTag: String, private val ident: String) : Page() {
    private fun network() = Client.networks.firstOrNull { it.optString("tag") == netTag }
    private fun member() = network()?.optJSONArray("members").objects().firstOrNull { it.optString("id") == ident }
    override fun title() = member()?.optString("name") ?: t("Membro", "Member")

    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val n = network() ?: return
        val m = member() ?: return
        val online = m.optBoolean("online")
        card(box) {
            pair("IPv4", m.optString("ip"))
            pair("Status", if (online) "Online" else "Offline")
            if (online) {
                pair(t("Canal", "Channel"), when (m.optString("link")) {
                    "direct" -> t("Direto", "Direct"); "relay" -> t("Por relay", "Relayed"); else -> "—"
                })
                if (!m.isNull("ping")) pair("Ping", "${m.optInt("ping")} ms")
                if (!m.isNull("loss")) pair(t("Perda", "Loss"), "%.1f %%".format(m.optDouble("loss")))
                if (!m.isNull("rx")) pair(t("Recebido / enviado", "Received / sent"), "${bytes(m.optLong("rx"))} / ${bytes(m.optLong("tx"))}")
            }
            m.text("role")?.let { pair(t("Função", "Role"), role(it)) }
            pair("ID", short(ident))
        }
        val list = mutableListOf<Pair<String, () -> Unit>>(t("Copiar IP", "Copy IP") to { copy(m.optString("ip")) })
        val name = m.optString("name")
        if (n.optString("kind") != "radmin") list += t("Mensagem", "Message") to { a.go(ChatPage("p:$ident")) }
        val kick = t("Expulsar", "Kick")
        when (n.optString("kind")) {
            "p2p" -> {
                if (n.optBoolean("owner")) list += kick to {
                    confirm("$kick $name?", kick) { Client.ask("kick", obj("tag" to netTag, "id" to ident), it) }
                }
                if (!online) list += t("Tirar da lista", "Remove from list") to {
                    Client.ask("forget", obj("tag" to netTag, "id" to ident)); a.back()
                }
            }
            "radmin" -> if (n.optBoolean("owner")) list += kick to {
                confirm("$kick $name?", kick) {
                    Client.ask("radmin_net", obj("request" to obj("Kick" to obj("network" to netTag, "member" to ident))), it)
                }
            }
            "server" -> if (n.optBoolean("owner") || (n.optBoolean("admin") && m.optString("role") == "Member")) {
                fun act(action: Any, done: (Result<Any?>) -> Unit) = Client.hub(n.optString("server"),
                    obj("Member" to obj("network" to n.optString("id"), "id" to ident, "action" to action)), done)
                val out = m.optBoolean("suspended")
                list += (if (out) t("Liberar", "Restore") else t("Suspender", "Suspend")) to {
                    act(obj("Suspend" to !out)) { r -> r.onFailure { error(it) } }
                }
                list += kick to { confirm("$kick $name?", kick) { act("Kick", it) } }
                val ban = t("Banir", "Ban")
                list += ban to { confirm("$ban $name?", ban) { act("Ban", it) } }
                list += t("Mudar IP", "Change IP") to {
                    form(t("Mudar IP", "Change IP"), null, listOf(Field.Text("IPv4", m.optString("ip")))) { v, done ->
                        act(obj("Ip" to v[0].trim()), done)
                    }
                }
                if (n.optBoolean("owner")) list += t("Mudar função", "Change role") to {
                    val f = Field.Choice(t("Função", "Role"), ROLES.map { role(it) }, ROLES.indexOf(m.optString("role")).coerceAtLeast(0))
                    form(t("Mudar função", "Change role"), null, listOf(f)) { v, done -> act(obj("Role" to ROLES[v[0].toInt()]), done) }
                }
            }
        }
        box.buttons(*list.toTypedArray())
    }
}

fun Ui.error(e: Throwable) =
    android.widget.Toast.makeText(c, e.message, android.widget.Toast.LENGTH_LONG).show()

class NetworkPage(private val netTag: String) : Page() {
    private fun network() = Client.networks.firstOrNull { it.optString("tag") == netTag }
    override fun title() = network()?.optString("name") ?: t("Rede", "Network")

    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val n = network() ?: return box.line(t("Você não está mais nesta rede.", "You are no longer in this network."), 15, th.dim).let { }
        if (n.optString("kind") == "server") {
            return with(HubNetwork(n.optString("server"), n.optString("id"))) { build(box, a) }
        }
        val name = n.optString("name")
        val leave = t("Sair da rede", "Leave network")
        val delete = t("Excluir rede", "Delete network")
        val list = mutableListOf<Pair<String, () -> Unit>>()
        val arg = obj("tag" to netTag)
        if (n.optString("kind") == "radmin") {
            list += leave to { confirm("$leave $name?", leave) { Client.ask("radmin_net", obj("request" to obj("Leave" to netTag)), it) } }
            if (n.optBoolean("owner")) list += delete to {
                confirm("$delete $name?", delete) { Client.ask("radmin_net", obj("request" to obj("Delete" to netTag)), it) }
            }
        } else {
            list += t("Chat da rede", "Network chat") to { a.go(ChatPage("n:$netTag")) }
            list += (if (n.optBoolean("enabled")) t("Desativar", "Disable") else t("Ativar", "Enable")) to { Client.ask("toggle", arg) }
            if (n.optBoolean("owner")) {
                val closed = n.optBoolean("closed")
                list += (if (closed) t("Permitir novos", "Allow new members") else t("Impedir novos", "Block new members")) to {
                    Client.ask("close", obj("tag" to netTag, "closed" to !closed))
                }
                if (n.optInt("banned") > 0) list += t("Readmitir expulsos", "Readmit removed") to { Client.ask("readmit", arg) }
                list += delete to {
                    confirm("$delete $name? " + t("Todos os membros perdem o acesso.", "Every member loses access."), delete) { Client.ask("delete", arg, it) }
                }
            } else {
                list += leave to { confirm("$leave $name?", leave) { Client.ask("leave", arg, it) } }
            }
        }
        box.buttons(*list.toTypedArray())
        card(box) { n.optJSONArray("members").objects().forEach { member(this, it, n, a) } }
        if (n.optString("kind") == "p2p") {
            box.line(t("Redes com senha não têm convites: sem servidor, não há quem os valide ou revogue.",
                "Password networks have no invites: without a server, nobody can validate or revoke them."), 13, th.dim)
        }
    }
}

// ---- convites

class InvitePage(private var link: String) : Page() {
    private var preview: JSONObject? = null
    private var error: String? = null
    private var busy = false
    override val live get() = false
    override fun title() = t("Usar convite", "Use invite")

    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        box.line(t("O convite só é usado depois que você confirmar. Nada se conecta sozinho.",
            "The invite is only used after you confirm. Nothing connects by itself."), 14, th.dim)
        val field = input(Field.Text(t("Link do convite", "Invite link"), link))
        box.addView(field, lp(bottom = 10))
        error?.let { box.line(it, 15, th.off) }
        val p = preview
        if (p == null) {
            box.addView(button(if (busy) t("Aguarde…", "Please wait…") else t("Ver convite", "View invite"), true) {
                link = field.text.toString().trim()
                check(a)
            }, lp(bottom = 8))
            box.addView(button(t("Ler QR Code", "Scan QR code")) { a.scan() }, lp())
            return
        }
        val v = p.getJSONObject("preview")
        val server = v.getJSONObject("server")
        val known = p.optBoolean("known")
        card(box) {
            line(v.optString("network"), 22, th.text, true)
            if (v.optString("description").isNotEmpty()) line(v.optString("description"), 15, th.dim)
            pair(t("Membros", "Members"), "${v.optInt("members")} (${v.optInt("online")} online)")
            pair(t("Você entra como", "You join as"), role(v.text("role")))
            if (!v.isNull("expires")) pair(t("Vale até", "Valid until"), date(v.getLong("expires")))
            pair(t("Servidor", "Server"), server.optString("name"))
            pair(t("Identidade", "Identity"), p.optString("fingerprint"))
            if (v.optBoolean("approval")) line(t("Um administrador precisa aprovar sua entrada.", "An administrator must approve you."), 14, th.dim)
        }
        if (!known) box.line(t(
            "Você ainda não usa este servidor. Continue só se confia em quem mandou o convite: ele verá seu IP e coordenará seus acessos.",
            "You don't use this server yet. Continue only if you trust whoever sent the invite: it will see your IP and coordinate your access."), 14, th.warn)
        val password = if (v.optBoolean("password")) input(Field.Text(t("Senha do convite", "Invite password"), secret = true))
            .also { it.hint = t("Senha do convite", "Invite password"); box.addView(it, lp(bottom = 10)) } else null
        val label = if (busy) t("Aguarde…", "Please wait…") else if (known) t("Entrar na rede", "Join network") else t("Confiar e entrar", "Trust and join")
        box.addView(button(label, true) {
            if (busy) return@button
            busy = true
            Client.ask("redeem", obj("link" to link, "password" to password?.text?.toString())) { r ->
                busy = false
                r.onFailure { error = it.message; a.redraw() }
                r.onSuccess {
                    val pending = (it as? JSONObject)?.optBoolean("pending") == true
                    val text = if (pending) t("Pedido enviado. Um administrador precisa aprovar.", "Request sent. An administrator must approve it.")
                        else if (Client.power) t("Você entrou na rede.", "You joined the network.")
                        else t("Você entrou na rede. Ligue a VPN para se conectar.", "You joined the network. Turn the VPN on to connect.")
                    android.widget.Toast.makeText(c, text, android.widget.Toast.LENGTH_LONG).show()
                    a.tab(Home())
                }
            }
        }, lp())
    }

    private fun check(a: MainActivity) {
        if (busy) return
        busy = true
        error = null
        a.redraw()
        Client.ask("preview", obj("link" to link)) { r ->
            busy = false
            r.onSuccess { preview = it as? JSONObject }
            r.onFailure { error = it.message }
            a.redraw()
        }
    }
}

/** O link aparece só aqui: o servidor guarda apenas o hash. */
class ShownPage(private val v: JSONObject) : Page() {
    override fun title() = t("Convite pronto", "Invite ready")
    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val rows = v.getJSONArray("qr").let { q -> (0 until q.length()).map { q.getString(it) } }
        val link = v.text("web") ?: v.getString("link")
        box.line(t("Mostre o QR Code ou envie o link. Ele não aparece de novo.", "Show the QR code or send the link. It is not shown again."), 14, th.dim)
        box.addView(ImageView(c).apply {
            setImageBitmap(Ui.qr(rows)); adjustViewBounds = true
            contentDescription = t("QR Code do convite", "Invite QR code")
        }, LinearLayout.LayoutParams(dp(300), dp(300)).apply { gravity = Gravity.CENTER_HORIZONTAL; bottomMargin = dp(12) })
        box.line(link, 13, th.dim).setTextIsSelectable(true)
        box.buttons(t("Compartilhar", "Share") to { a.share(link) }, t("Copiar", "Copy") to { copy(link) })
    }
}

// ---- servidores

class ServersPage : Page() {
    override fun title() = t("Servidores", "Servers")
    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        Client.servers.forEach { s ->
            card(box) {
                line(s.optString("name"), 17, th.text, true)
                val on = s.optBoolean("online")
                val state = if (on) "Online" else if (!s.optBoolean("enabled")) t("Desativado", "Disabled")
                    else if (!Client.power) t("Ligue a VPN para se conectar", "Turn the VPN on to connect")
                    else s.text("error") ?: t("Conectando…", "Connecting…")
                line(state, 14, if (on) th.status else th.warn)
                setOnClickListener { a.go(ServerPage(s.optString("id"))) }
            }
        }
        box.buttons(
            t("Usar convite", "Use invite") to { a.go(InvitePage("")) },
            t("Adicionar servidor", "Add server") to {
                form(t("Adicionar servidor", "Add server"),
                    t("Cole o endereço completo: identidade@endereço:porta. A identidade garante que ninguém se passe pelo servidor.",
                        "Paste the full address: identity@address:port. The identity ensures nobody can impersonate the server."),
                    listOf(Field.Text(t("Endereço", "Address")), Field.Text(t("Senha (se houver)", "Password (if any)"), secret = true))) { v, done ->
                    Client.ask("add_server", obj("address" to v[0], "password" to v[1]), done)
                }
            },
        )
        card(box) {
            toggle(t("Hospedar um servidor neste aparelho", "Host a server on this device"), Client.options.optBoolean("host")) { on ->
                Client.ask("host", obj("on" to on)) { r -> r.onFailure { error(it) } }
            }
            line(t("Funciona enquanto a Malha estiver aberta ou a VPN ligada. Em dados móveis quase sempre há CGNAT: defina um relay de apoio nas configurações do servidor. Gasta mais bateria.",
                "Works while Malha is open or the VPN is on. Mobile data is almost always behind CGNAT: set a helper relay in the server settings. Uses more battery."), 13, th.dim)
            Client.view.text("host_error")?.let { line(it, 14, th.off) }
        }
    }
}

class ServerPage(private val ident: String) : Page() {
    private var tab = 0
    private var data: Any? = null
    private fun server() = Client.servers.firstOrNull { it.optString("id") == ident }
    override fun title() = server()?.optString("name") ?: t("Servidor", "Server")

    private val kinds = listOf("Networks", "Status", "Users", "Events")
    override fun load(a: MainActivity) {
        if (server()?.let { it.optBoolean("admin") && it.optBoolean("online") } != true) return
        val at = tab
        Client.hub(ident, kinds[at]) { r -> r.onSuccess { if (at == tab) { data = it.reply(kinds[at]); a.refresh() } } }
    }

    private fun Ui.run(request: Any, a: MainActivity) = Client.hub(ident, request) { r -> r.onFailure { error(it) }; load(a) }

    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val s = server() ?: return
        val online = s.optBoolean("online")
        val admin = online && s.optBoolean("admin")
        s.text("description")?.takeIf { it.isNotEmpty() }?.let { box.line(it, 14, th.dim) }
        box.line(t("Identidade: ", "Identity: ") + s.optString("fingerprint"), 13, th.dim)
        val list = mutableListOf<Pair<String, () -> Unit>>()
        if (online && s.optBoolean("can_create")) list += t("Nova rede", "New network") to {
            form(t("Nova rede", "New network"), null, listOf(Field.Text(t("Nome", "Name")), Field.Text(t("Descrição", "Description")),
                Field.Text(t("Faixa de IPs (opcional)", "IP range (optional)")))) { v, done ->
                Client.ask("create_on", obj("server" to ident, "name" to v[0], "description" to v[1], "subnet" to v[2])) { done(it); load(a) }
            }
        }
        list += (if (s.optBoolean("enabled")) t("Desativar", "Disable") else t("Ativar", "Enable")) to { Client.ask("toggle_server", obj("id" to ident)) }
        list += t("Remover", "Remove") to {
            confirm(t("Remover este servidor da lista? Você continua membro das redes dele.", "Remove this server from the list? You stay a member of its networks."),
                t("Remover", "Remove")) { Client.ask("remove_server", obj("id" to ident)) { r -> it(r); a.back() } }
        }
        if (admin) list += listOf(
            t("Configurações", "Settings") to { settings() },
            t("Senha de entrada", "Entry password") to {
                form(t("Senha de entrada", "Entry password"), t("Quem souber entra no servidor sem convite, mas não nas redes. Vazia, tira a senha.",
                    "Anyone who knows it can enter the server without an invite, but not its networks. Empty removes it."),
                    listOf(Field.Text(t("Nova senha", "New password"), secret = true))) { v, done ->
                    Client.hub(ident, obj("ServerPassword" to v[0].ifEmpty { null }), done)
                }
            },
            t("Salvar cópia", "Save backup") to {
                Client.hub(ident, "Export") { r -> r.onFailure { error(it) }; r.onSuccess { a.save("malha-servidor.json", it.reply("Export") as String) } }
            },
            t("Restaurar cópia", "Restore backup") to {
                a.pick { text ->
                    confirm(t("Restaurar esta cópia? As redes, os membros e os convites atuais serão substituídos.",
                        "Restore this backup? Current networks, members and invites are replaced."), t("Restaurar", "Restore")) { Client.hub(ident, obj("Import" to text), it) }
                }
            },
            t("Reiniciar", "Restart") to {
                confirm(t("Reiniciar o servidor?", "Restart the server?"), t("Reiniciar", "Restart")) { Client.hub(ident, "Restart", it) }
            },
        )
        box.buttons(*list.toTypedArray())
        val mine = Client.networks.filter { it.optString("server") == ident }
        if (!admin) return networks(box, mine, a)
        box.buttons(*listOf(t("Redes", "Networks"), t("Painel", "Dashboard"), t("Usuários", "Users"), t("Histórico", "History"))
            .mapIndexed { i, n -> (if (i == tab) "• $n" else n) to { tab = i; data = null; load(a); a.redraw() } }.toTypedArray())
        when (tab) {
            0 -> networks(box, (data as? JSONArray).objects(), a)
            1 -> (data as? JSONObject)?.let { d ->
                card(box) {
                    pair(t("Versão", "Version"), d.optString("version"))
                    pair(t("No ar há", "Uptime"), d.optLong("uptime").let { "${it / 86400} d ${it / 3600 % 24} h ${it / 60 % 60} min" })
                    pair("CPU", "%.1f %%".format(d.optDouble("cpu")))
                    pair(t("Memória", "Memory"), bytes(d.optLong("memory")))
                    pair(t("Conectados", "Connected"), "${d.optInt("online")} / ${d.optInt("users")}")
                    pair(t("Redes", "Networks"), d.optString("networks"))
                    pair(t("Diretas / por relay", "Direct / relayed"), "${d.optInt("direct")} / ${d.optInt("relayed")}")
                    pair(t("Ping / perda", "Ping / loss"), "${d.optInt("rtt_ms")} ms / %.2f %%".format(d.optDouble("loss")))
                    pair(t("Relay recebeu / enviou", "Relay in / out"), "${bytes(d.optLong("relay_rx"))} / ${bytes(d.optLong("relay_tx"))}")
                }
            }
            2 -> (data as? JSONArray).objects().forEach { u ->
                val uid = u.optString("id")
                val name = u.optString("name")
                val (isAdmin, banned) = u.optBoolean("admin") to u.optBoolean("banned")
                card(box) {
                    line(name + (if (isAdmin) "  admin" else "") + if (banned) t("  banido", "  banned") else "", 16, th.text, true)
                    line(if (u.optBoolean("online")) "online" else t("visto em ", "seen ") + date(u.optLong("seen")), 13, th.dim)
                    if (uid != Client.view.optString("id")) {
                        fun act(label: String, action: Any) = label to {
                            confirm("$label: $name?", label) { done ->
                                Client.hub(ident, obj("User" to obj("id" to uid, "action" to action))) { done(it); load(a) }
                            }
                        }
                        buttons(
                            act(if (isAdmin) t("Tirar admin", "Remove admin") else t("Tornar admin", "Make admin"), obj("Admin" to !isAdmin)),
                            act(if (banned) t("Perdoar", "Unban") else t("Banir", "Ban"), obj("Ban" to !banned)),
                            act(t("Excluir", "Delete"), "Remove"),
                        )
                    }
                }
            }
            else -> card(box) {
                (data as? JSONArray).objects().take(200).forEach {
                    line("${date(it.optLong("at"))}  ${it.optString("actor")}", 12, th.dim)
                    line(it.optString("text"), 14)
                }
            }
        }
    }

    private fun Ui.networks(box: LinearLayout, list: List<JSONObject>, a: MainActivity) {
        if (list.isEmpty()) box.line(t("Nenhuma rede ainda.", "No networks yet."), 14, th.dim)
        list.forEach { n ->
            card(box) {
                line(n.optString("name"), 16, th.text, true)
                line(t("${n.optJSONArray("members").objects().size} membro(s)", "${n.optJSONArray("members").objects().size} member(s)"), 13, th.dim)
                setOnClickListener { a.go(HubNetwork(ident, n.optString("id"))) }
            }
        }
    }

    private fun Ui.settings() = Client.hub(ident, "Settings") { r ->
        r.onFailure { error(it) }
        val s = r.getOrNull().reply("Settings") as? JSONObject ?: return@hub
        val yes = listOf(t("Sim", "Yes"), t("Não", "No"))
        fun flag(k: String, label: String) = k to Field.Choice(label, yes, if (s.optBoolean(k)) 0 else 1)
        fun text(k: String, label: String) = k to Field.Text(label, s.text(k).orEmpty())
        val addrs = s.optJSONArray("addrs") ?: JSONArray()
        val fields = listOf(
            text("name", t("Nome", "Name")), text("description", t("Descrição", "Description")),
            flag("public", t("Aberto a qualquer pessoa", "Open to anyone")),
            flag("admins_create", t("Só admins criam redes", "Only admins create networks")),
            "addrs" to Field.Text(t("Domínio ou IP público", "Domain or public IP"), (0 until addrs.length()).joinToString(", ") { addrs.getString(it) }),
            text("web", t("Site dos convites (https)", "Invite site (https)")), text("relay", t("URL pública do relay", "Public relay URL")),
            text("aux_relay", t("Relay de apoio (CGNAT): publico ou URL", "Helper relay (CGNAT): publico or URL")),
            text("port", t("Porta do servidor (UDP)", "Server port (UDP)")), text("relay_port", t("Porta do relay (TCP)", "Relay port (TCP)")),
            text("web_port", t("Porta da página (TCP)", "Page port (TCP)")), text("max_users", t("Máximo de usuários", "Max users")),
            text("max_networks", t("Máximo de redes", "Max networks")), text("relay_kbps", t("Relay por membro (KB/s)", "Relay per member (KB/s)")),
            flag("relay_open", t("Relay aberto a todos", "Relay open to everyone")),
        )
        form(t("Configurações do servidor", "Server settings"),
            t("Portas, relay de apoio e limite de banda valem ao reiniciar o servidor.", "Ports, helper relay and bandwidth limit apply after restarting the server."),
            fields.map { it.second }) { v, done ->
            val out = JSONObject(s.toString())
            fields.forEachIndexed { i, (k, _) ->
                when (k) {
                    "public", "admins_create", "relay_open" -> out.put(k, v[i] == "0")
                    "addrs" -> out.put(k, JSONArray(v[i].split(',').map { it.trim() }.filter { it.isNotEmpty() }))
                    "web", "relay", "aux_relay" -> out.put(k, v[i].trim().ifEmpty { null } ?: JSONObject.NULL)
                    "name", "description" -> out.put(k, v[i])
                    else -> out.put(k, v[i].trim().toLongOrNull()
                        ?: return@form done(Result.failure(Exception(t("Confira os campos numéricos.", "Check the numeric fields.")))))
                }
            }
            Client.hub(ident, obj("SetSettings" to out), done)
        }
    }
}

/** Uma rede de servidor, com o que o papel da pessoa permite. */
class HubNetwork(private val server: String, private val ident: String) : Page() {
    private var tab = 0
    private var data: Any? = null
    /** Visão de administrador do servidor, para redes em que ele não está. */
    private var outside: JSONObject? = null
    private fun network() = Client.networks.firstOrNull { it.optString("id") == ident && it.optString("server") == server } ?: outside
    override fun title() = network()?.optString("name") ?: t("Rede", "Network")
    private val arg get() = obj("network" to ident)

    override fun load(a: MainActivity) {
        val s = Client.servers.firstOrNull { it.optString("id") == server }
        if (s?.optBoolean("online") != true) return
        if (s.optBoolean("admin")) Client.hub(server, "Networks") { r ->
            outside = (r.getOrNull().reply("Networks") as? JSONArray).objects().firstOrNull { it.optString("id") == ident }
                ?.put("admin", true)?.put("owner", true)?.put("can_invite", true)?.put("kind", "server")?.put("server", server)
            if (tab == 0) a.refresh()
        }
        val (request, kind) = when (tab) { 1 -> "Invites" to "Invites"; 2 -> "Pending" to "Bans"; 3 -> "Bans" to "Bans"; else -> return }
        val at = tab
        Client.hub(server, obj(request to arg)) { r -> if (at == tab) { data = r.getOrNull().reply(kind); a.refresh() } }
    }

    private fun Ui.act(request: Any, a: MainActivity) = Client.hub(server, request) { r -> r.onFailure { error(it) }; load(a) }

    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val n = network() ?: return
        val joined = Client.networks.any { it.optString("id") == ident && it.optString("server") == server }
        val (admin, owner) = n.optBoolean("admin") to n.optBoolean("owner")
        val name = n.optString("name")
        n.text("description")?.takeIf { it.isNotEmpty() }?.let { box.line(it, 14, th.dim) }
        if (joined) box.line(t("Seu IP: ", "Your IP: ") + n.optString("ip") + "  ·  " + role(n.text("role")), 14, th.dim)
        val list = mutableListOf<Pair<String, () -> Unit>>()
        if (n.optBoolean("can_invite")) list += t("Convidar", "Invite") to { invite(n, a) }
        if (joined) list += t("Chat da rede", "Network chat") to { a.go(ChatPage("n:" + n.optString("tag"))) }
        if (admin) list += t("Editar", "Edit") to {
            form(t("Editar rede", "Edit network"), null, listOf(Field.Text(t("Nome", "Name"), name),
                Field.Text(t("Descrição", "Description"), n.text("description").orEmpty()),
                Field.Choice(t("Quem pode convidar", "Who can invite"), ROLES.map { role(it) }, ROLES.indexOf(n.optString("invite_role")).coerceAtLeast(0)),
                Field.Text(t("Máximo de membros", "Max members"), n.optString("max_members")))) { v, done ->
                val max = v[3].trim().toLongOrNull() ?: return@form done(Result.failure(Exception(t("Número inválido.", "Invalid number."))))
                Client.hub(server, obj("Edit" to arg.put("name", v[0]).put("description", v[1])
                    .put("invite_role", ROLES[v[2].toInt()]).put("max_members", max)), done)
            }
        }
        if (joined) t("Sair da rede", "Leave network").let { s ->
            list += s to { confirm("$s $name?", s) { Client.hub(server, obj("Leave" to arg)) { r -> it(r); if (r.isSuccess) a.back() } } }
        }
        if (owner) t("Excluir rede", "Delete network").let { s ->
            list += s to {
                confirm("$s $name? " + t("Todos os membros perdem o acesso.", "Every member loses access."), s) {
                    Client.hub(server, obj("Delete" to arg)) { r -> it(r); if (r.isSuccess) a.back() }
                }
            }
        }
        box.buttons(*list.toTypedArray())
        val tabs = mutableListOf(t("Membros", "Members"), t("Convites", "Invites"))
        if (admin) tabs += listOf(t("Pedidos", "Requests") + if (n.optInt("pending") > 0) " ●" else "", t("Banidos", "Banned"))
        box.buttons(*tabs.mapIndexed { i, s -> (if (i == tab) "• $s" else s) to { tab = i; data = null; load(a); a.redraw() } }.toTypedArray())
        when (tab) {
            0 -> card(box) { n.optJSONArray("members").objects().forEach { member(this, it, n, a) } }
            1 -> invites(box, admin, a)
            else -> people(box, a)
        }
    }

    private fun Ui.invite(n: JSONObject, a: MainActivity) {
        // Ninguém convida para um papel acima do seu.
        val roles = ROLES.take(1 + ROLES.indexOf(n.text("role") ?: "Owner").coerceAtLeast(0))
        form(t("Novo convite", "New invite"), t("Deixe a validade ou os usos em branco para não ter limite.", "Leave expiry or uses empty for no limit."), listOf(
            Field.Text(t("Validade (30m, 12h, 7d)", "Expiry (30m, 12h, 7d)"), "7d"), Field.Text(t("Máximo de usos", "Max uses")),
            Field.Text(t("Senha (opcional)", "Password (optional)"), secret = true),
            Field.Choice(t("Aprovar cada entrada", "Approve each entry"), listOf(t("Não", "No"), t("Sim", "Yes"))),
            Field.Choice(t("Entra como", "Joins as"), roles.map { role(it) }))) { v, done ->
            val uses = v[1].trim()
            if (uses.isNotEmpty() && uses.toLongOrNull() == null) return@form done(Result.failure(Exception(t("Número inválido.", "Invalid number."))))
            Client.ask("invite", obj("server" to server, "network" to ident, "validity" to v[0], "max_uses" to uses.toLongOrNull(),
                "password" to v[2], "approval" to (v[3] == "1"), "role" to roles[v[4].toInt()])) { r ->
                done(r)
                r.onSuccess { a.go(ShownPage(it as JSONObject)) }
            }
        }
    }

    private fun Ui.invites(box: LinearLayout, admin: Boolean, a: MainActivity) {
        val list = (data as? JSONArray).objects()
        if (admin && list.any { it.optString("state") == "Active" }) t("Revogar todos", "Revoke all").let { s ->
            box.addView(button(s) { confirm("$s?", s) { done -> Client.hub(server, obj("InviteRevoke" to arg.put("invite", JSONObject.NULL))) { done(it); load(a) } } }, lp(bottom = 8))
        }
        if (data != null && list.isEmpty()) box.line(t("Nenhum convite.", "No invites."), 14, th.dim)
        list.forEach { i ->
            val (state, color) = when (i.optString("state")) {
                "Active" -> t("Ativo", "Active") to th.status
                "Expired" -> t("Expirado", "Expired") to th.dim
                "Exhausted" -> t("Esgotado", "Used up") to th.dim
                else -> t("Revogado", "Revoked") to th.off
            }
            val key = i.optString("id")
            card(box) {
                line("$key · $state", 15, color, true)
                line(t("por ", "by ") + i.optString("creator_name") + " · " + date(i.optLong("created")), 13, th.dim)
                val max = if (i.isNull("max_uses")) "∞" else i.optString("max_uses")
                line("${role(i.text("role"))} · ${i.optInt("uses")}/$max " + t("usos · ", "uses · ") +
                    (if (i.isNull("expires")) t("não expira", "never expires") else t("até ", "until ") + date(i.optLong("expires"))) +
                    (if (i.optBoolean("password")) t(" · com senha", " · password") else "") +
                    (if (i.optBoolean("approval")) t(" · com aprovação", " · approval") else ""), 13, th.dim)
                val who = i.optJSONArray("joined")
                if (who != null && who.length() > 0) line(t("Entraram: ", "Joined: ") + (0 until who.length()).joinToString { who.getString(it) }, 13, th.dim)
                if (i.optString("state") != "Revoked") buttons(
                    t("Editar", "Edit") to {
                        form(t("Editar convite", "Edit invite"), t("A validade conta a partir de agora, em horas. Em branco, não há limite.",
                            "Expiry counts from now, in hours. Empty means no limit."), listOf(Field.Text(t("Validade em horas", "Expiry in hours")),
                            Field.Text(t("Máximo de usos", "Max uses"), if (i.isNull("max_uses")) "" else i.optString("max_uses")))) { v, done ->
                            val (h, m) = v.map { it.trim() }
                            if (listOf(h, m).any { it.isNotEmpty() && (it.toLongOrNull() ?: 0) <= 0 }) {
                                return@form done(Result.failure(Exception(t("Número inválido.", "Invalid number."))))
                            }
                            Client.hub(server, obj("InviteEdit" to arg.put("invite", key).put("ttl", h.toLongOrNull()?.times(3600) ?: JSONObject.NULL)
                                .put("max_uses", m.toLongOrNull() ?: JSONObject.NULL))) { done(it); load(a) }
                        }
                    },
                    t("Revogar", "Revoke") to { act(obj("InviteRevoke" to arg.put("invite", key)), a) },
                )
            }
        }
    }

    /** Pedidos de entrada e banidos chegam no mesmo formato. */
    private fun Ui.people(box: LinearLayout, a: MainActivity) {
        val list = (data as? JSONArray).objects()
        if (data != null && list.isEmpty()) box.line(t("Ninguém aqui.", "Nobody here."), 14, th.dim)
        list.forEach { p ->
            val who = p.optString("id")
            card(box) {
                line(p.optString("name"), 16, th.text, true)
                line("${short(who)} · ${date(p.optLong("at"))}", 13, th.dim)
                fun decide(yes: Boolean) = act(obj("Decide" to arg.put("id", who).put("accept", yes)), a)
                if (tab == 2) buttons(t("Aprovar", "Approve") to { decide(true) }, t("Recusar", "Decline") to { decide(false) })
                else buttons(t("Perdoar", "Unban") to { act(obj("Member" to arg.put("id", who).put("action", "Unban")), a) })
            }
        }
    }
}

// ---- chat

private fun chatName(k: String): String {
    val id = k.drop(2)
    if (k.startsWith("n:")) return "# " + (Client.networks.firstOrNull { it.optString("tag") == id }?.optString("name") ?: "?")
    return Client.networks.flatMap { it.optJSONArray("members").objects() }.firstOrNull { it.optString("id") == id }?.optString("name")
        ?: Client.chats[k]?.lastOrNull { !it.mine }?.name ?: "?"
}

class ChatsPage : Page() {
    override fun title() = "Chat"
    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val all = LinkedHashSet<String>()
        val p2p = Client.networks.filter { it.optString("kind") != "radmin" }
        p2p.forEach { all += "n:" + it.optString("tag") }
        p2p.flatMap { it.optJSONArray("members").objects() }.filter { it.optBoolean("online") }.forEach { all += "p:" + it.optString("id") }
        all += Client.chats.keys
        if (all.isEmpty()) box.line(t("Entre numa rede para conversar.", "Join a network to chat."), 14, th.dim)
        all.forEach { k ->
            card(box) {
                line(chatName(k) + if (k in Client.unread) "  ●" else "", 16, if (k in Client.unread) th.warn else th.text, true)
                Client.chats[k]?.lastOrNull()?.let { line(it.text.take(80), 13, th.dim) }
                setOnClickListener { a.go(ChatPage(k)) }
            }
        }
    }
}

class ChatPage(private val key: String) : Page() {
    override val live get() = false
    override fun title() = chatName(key)
    private var log: LinearLayout? = null
    private val refresh = { log?.let { l -> fill?.invoke(l) }; Unit }
    private var fill: ((LinearLayout) -> Unit)? = null

    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        Client.reading = key
        Client.unread.remove(key)
        val list = column()
        fill = { l ->
            l.removeAllViews()
            Client.chats[key].orEmpty().takeLast(200).forEach { m ->
                val b = column(10)
                if (!m.mine) b.line(m.name, 12, th.accent, true)
                b.addView(label(m.text, 15, if (m.mine) th.buttonText else th.text).apply { setTextIsSelectable(true) })
                b.background = box(if (m.mine) th.button else th.card, 12)
                l.addView(b, lp(-2, bottom = 6).apply { gravity = if (m.mine) Gravity.END else Gravity.START })
            }
        }
        log = list
        fill!!(list)
        box.addView(list, lp(bottom = 10))
        val r = row()
        val field = input(Field.Text(t("Mensagem", "Message"))).apply { hint = t("Escreva uma mensagem", "Write a message") }
        r.addView(field, lp(weight = 1f, end = 8))
        r.addView(button(t("Enviar", "Send"), true) {
            val text = field.text.toString().trim()
            if (text.isNotEmpty()) Client.say(key, text) { res ->
                res.onSuccess { field.setText("") }
                res.onFailure { error(it) }
            }
        }, lp(-2))
        box.addView(r, lp())
        // Mensagens novas entram sem apagar o que está sendo digitado.
        box.addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
            override fun onViewAttachedToWindow(v: View) { Client.watchers.add(refresh) }
            override fun onViewDetachedFromWindow(v: View) {
                Client.watchers.remove(refresh)
                if (Client.reading == key) Client.reading = null
            }
        })
    }
}

// ---- ajustes

class SettingsPage : Page() {
    override fun title() = t("Ajustes", "Settings")
    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val o = Client.options
        fun set(k: String) = { on: Boolean -> Client.ask("options", obj(k to on)) }
        card(box) {
            pair(t("Nome", "Name"), Client.view.optString("name"))
            pair("ID", short(Client.view.optString("id")))
            buttons(t("Alterar nome", "Change name") to {
                form(t("Alterar nome", "Change name"), null, listOf(Field.Text(t("Nome", "Name"), Client.view.optString("name")))) { v, done ->
                    Client.ask("name", obj("name" to v[0]), done)
                }
            }, t("Copiar ID", "Copy ID") to { copy(Client.view.optString("id")) })
        }
        card(box) {
            toggle(t("Notificações de chat", "Chat notifications"), o.optBoolean("notifications"), set("notifications"))
            toggle(t("Escudo: ninguém acessa este aparelho", "Shield: block access to this device"), o.optBoolean("shield"), set("shield"))
            toggle(t("Só meus servidores (sem relays públicos)", "Only my servers (no public relays)"), o.optBoolean("independent"), set("independent"))
            toggle("English", o.optBoolean("english"), set("english"))
            toggle(t("Redes Radmin", "Radmin networks"), o.optBoolean("radmin")) {
                Client.ask("radmin", obj("on" to it, "relay" to o.optBoolean("radmin_relay")))
            }
            val apps = Apps(c)
            toggle(t("Partidas em rede local pela VPN", "LAN games over the VPN"), apps.lan) { apps.lan = it; MalhaService.reopen() }
        }
        box.buttons(
            t("Aplicativos na VPN", "Apps in the VPN") to { a.go(AppsPage()) },
            t("Personalizar", "Customize") to { a.go(ThemePage()) },
            t("VPN sempre ativa", "Always-on VPN") to { a.startActivity(Intent(android.provider.Settings.ACTION_VPN_SETTINGS)) },
        )
        box.line(t("Só as redes virtuais passam pela VPN. O resto da sua internet segue o caminho normal.",
            "Only the virtual networks go through the VPN. The rest of your internet takes its normal path."), 13, th.dim)
    }
}

class AppsPage : Page() {
    override val live get() = false
    override fun title() = t("Aplicativos na VPN", "Apps in the VPN")
    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val prefs = Apps(c)
        val modes = listOf("todos" to t("Todos", "All"), "so" to t("Só os marcados", "Only selected"), "menos" to t("Menos os marcados", "Except selected"))
        box.buttons(*modes.map { (k, s) -> (if (prefs.mode == k) "• $s" else s) to { prefs.mode = k; MalhaService.reopen(); a.redraw() } }.toTypedArray())
        if (prefs.mode == "todos") return
        val pm = c.packageManager
        val main = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        pm.queryIntentActivities(main, 0).map { it.activityInfo.applicationInfo }.distinctBy { it.packageName }
            .filter { it.packageName != c.packageName }.map { it.packageName to pm.getApplicationLabel(it).toString() }
            .sortedBy { it.second.lowercase() }.forEach { (pkg, name) ->
                box.addView(CheckBox(c).apply {
                    text = name; textSize = th.sp(15); setTextColor(th.text); minHeight = dp(48)
                    isChecked = pkg in prefs.chosen
                    setOnCheckedChangeListener { _, on ->
                        prefs.chosen = if (on) prefs.chosen + pkg else prefs.chosen - pkg
                        MalhaService.reopen()
                    }
                }, lp())
            }
    }
}

class ThemePage : Page() {
    override fun title() = t("Personalizar", "Customize")
    override fun Ui.build(box: LinearLayout, a: MainActivity) {
        val look = Client.view.optJSONObject("look") ?: return
        fun edit(f: JSONObject.() -> Unit) = Client.ask("theme", obj("look" to JSONObject(look.toString()).apply(f))) { r -> r.onFailure { error(it) } }
        box.line(t("Os temas são os mesmos do computador: copie lá e cole aqui, ou o contrário.",
            "Themes are the same as on the desktop: copy there and paste here, or the other way."), 14, th.dim)
        box.buttons(
            t("Copiar tema", "Copy theme") to { copy(look.toString(2)) },
            t("Colar tema", "Paste theme") to {
                val clip = c.getSystemService(android.content.ClipboardManager::class.java).primaryClip?.getItemAt(0)?.coerceToText(c)
                Client.ask("import_theme", obj("text" to clip.toString())) { r -> r.onFailure { error(it) } }
            },
            t("Salvar em arquivo", "Save to file") to { a.save("tema-malha.json", look.toString(2)) },
            t("Abrir arquivo", "Open file") to { a.pick { x -> Client.ask("import_theme", obj("text" to x)) { r -> r.onFailure { error(it) } } } },
            t("Tema claro ou escuro", "Light or dark theme") to { Client.ask("reset_theme", obj("light" to !look.optBoolean("light"))) },
        )
        card(box) {
            listOf(Triple("text", t("Tamanho do texto (%)", "Text size (%)"), 5), Triple("radius", t("Cantos", "Corners"), 2), Triple("gap", t("Espaço entre redes", "Spacing"), 2)).forEach { (k, s, step) ->
                val r = row()
                r.addView(label("$s: ${look.optInt(k)}", 15), lp(weight = 1f))
                r.addView(button("−") { edit { put(k, (look.optInt(k) - step).coerceAtLeast(0)) } }, lp(-2, end = 6))
                r.addView(button("+") { edit { put(k, look.optInt(k) + step) } }, lp(-2))
                addView(r, lp(bottom = 6))
            }
            listOf("show_ip" to t("Meu IP", "My IP"), "show_member_ip" to t("IP dos membros", "Member IPs"), "show_signal" to t("Sinal", "Signal"),
                "show_star" to t("Estrela do dono", "Owner star"), "show_offline" to t("Membros offline", "Offline members")).forEach { (k, s) ->
                toggle(s, look.optBoolean(k)) { edit { put(k, it) } }
            }
        }
        card(box) {
            line(t("Cores", "Colors"), 16, th.text, true)
            val colors = look.optJSONObject("colors") ?: return@card
            colors.keys().asSequence().toList().chunked(2).forEach { two ->
                val r = row()
                two.forEach { k ->
                    val now = colors.optString(k)
                    val swatch = View(c).apply { background = box(android.graphics.Color.parseColor(now), 6, th.border) }
                    val cell = row().apply { minimumHeight = dp(44) }
                    cell.addView(swatch, LinearLayout.LayoutParams(dp(26), dp(26)).apply { marginEnd = dp(8) })
                    cell.addView(label(k, 14))
                    cell.setOnClickListener {
                        form(k, null, listOf(Field.Text(t("Cor (#rrggbb)", "Color (#rrggbb)"), now))) { v, done ->
                            if (!Regex("#[0-9a-fA-F]{6}").matches(v[0].trim())) done(Result.failure(Exception(t("Use #rrggbb.", "Use #rrggbb."))))
                            else Client.ask("theme", obj("look" to JSONObject(look.toString()).apply { getJSONObject("colors").put(k, v[0].trim()) }), done)
                        }
                    }
                    r.addView(cell, lp(weight = 1f))
                }
                addView(r)
            }
        }
        card(box) {
            val o = Client.options
            line(t("Tema por código (Rhai)", "Theme by code (Rhai)"), 16, th.text, true)
            line(t("Use a função aparencia(app, tema) do mesmo script do computador. No celular, a função janela não muda a tela.",
                "Use the aparencia(app, tema) function of the same desktop script. On the phone, the janela function does not change the screen."), 13, th.dim)
            Client.view.text("script_error")?.let { line(it, 13, th.off) }
            buttons(t("Editar código", "Edit code") to {
                form(t("Código", "Code"), null, listOf(Field.Text("Rhai", Client.view.optString("script_text"), lines = 12))) { v, done ->
                    Client.ask("script", obj("text" to v[0], "on" to true), done)
                }
            })
            toggle(t("Usar o código", "Use the code"), o.optBoolean("script")) {
                Client.ask("script", obj("text" to Client.view.optString("script_text"), "on" to it)) { r -> r.onFailure { e -> error(e) } }
            }
        }
    }
}
