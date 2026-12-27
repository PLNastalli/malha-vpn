package com.malha.vpn

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.os.Build
import android.os.Handler
import android.os.Looper
import org.json.JSONArray
import org.json.JSONObject
import kotlin.concurrent.thread

/** `obj("a" to 1)` como objeto JSON. Nulos viram `null`. */
fun obj(vararg p: Pair<String, Any?>) =
    JSONObject().apply { p.forEach { put(it.first, it.second ?: JSONObject.NULL) } }

fun JSONArray?.objects(): List<JSONObject> =
    if (this == null) emptyList() else (0 until length()).mapNotNull { optJSONObject(it) }

/** Texto, ou nulo se ausente (`optString` devolveria "null"). */
fun JSONObject.text(k: String): String? = if (isNull(k)) null else optString(k)

class Message(val mine: Boolean, val name: String, val text: String)

/**
 * A sessão do núcleo, única no processo: a tela e o serviço de VPN usam a mesma. Tudo
 * aqui roda na thread principal, menos a leitura dos acontecimentos.
 */
object Client {
    var view = JSONObject(); private set
    var error: String? = null; private set
    /** Conversas por rede (`n:` + tag) ou pessoa (`p:` + id). */
    val chats = LinkedHashMap<String, MutableList<Message>>()
    val unread = HashSet<String>()
    var reading: String? = null

    /** Avisados a cada mudança. */
    val watchers = LinkedHashSet<() -> Unit>()

    private lateinit var app: Context
    private lateinit var vault: Vault
    private val main = Handler(Looper.getMainLooper())
    private val waits = HashMap<Long, (Result<Any?>) -> Unit>()
    private var session = 0L
    private var next = 1L
    private var watching = false

    val power get() = view.optBoolean("power")
    val wanted get() = view.optBoolean("wanted")
    val networks get() = view.optJSONArray("networks").objects()
    val servers get() = view.optJSONArray("servers").objects()
    val options get() = view.optJSONObject("options") ?: JSONObject()

    fun t(pt: String, en: String) = if (options.optBoolean("english")) en else pt

    fun start(context: Context) {
        if (session != 0L) return
        app = context.applicationContext
        vault = Vault(app)
        try {
            Core.init(app)
            session = Core.start(vault.load(), app.filesDir.path, Build.MODEL ?: "Android")
            error = null
        } catch (e: Exception) {
            // Não começa do zero: isso apagaria a identidade e as redes.
            error = e.message ?: e.toString()
            return
        }
        val s = session
        thread(name = "malha-eventos", isDaemon = true) {
            while (true) {
                val e = Core.next(s, 60_000) ?: continue
                val json = JSONObject(e)
                main.post { heard(json) }
                if (json.has("closed")) break
            }
            Core.stop(s)
        }
        // A tela avisa quando aparece; o serviço sozinho não precisa de detalhes.
        ask("visible", obj("on" to false))
        if (!watching) { watching = true; watchNetwork() }
    }

    /** Pede algo ao núcleo. `done` recebe a resposta na thread principal. */
    fun ask(cmd: String, args: JSONObject? = null, done: (Result<Any?>) -> Unit = {}) {
        val id = next++
        waits[id] = done
        val json = obj("id" to id, "do" to obj(cmd to args)).toString()
        val refused = if (session == 0L) error ?: "o núcleo não iniciou" else Core.send(session, json)
        if (refused != null) waits.remove(id)?.invoke(Result.failure(Exception(refused)))
    }

    /** Pedido a um servidor, no formato de `hub::Request`. */
    fun hub(server: String, request: Any, done: (Result<Any?>) -> Unit = {}) =
        ask("hub", obj("server" to server, "request" to request), done)

    fun say(target: String, text: String, done: (Result<Any?>) -> Unit) {
        val k = if (target.startsWith("n:")) "network" else "peer"
        ask("chat", obj(k to target.drop(2), "text" to text)) { r ->
            if (r.isSuccess) add(target, Message(true, view.optString("name"), text))
            done(r)
        }
    }

    private fun add(target: String, m: Message) {
        val log = chats.getOrPut(target) { mutableListOf() }
        log.add(m)
        if (log.size > 500) log.removeAt(0)
        changed()
    }

    private fun changed() = watchers.toList().forEach { it() }

    private fun heard(e: JSONObject) {
        e.optJSONObject("view")?.let { view = it; changed(); MalhaService.sync(app) }
        e.text("save")?.let {
            try { vault.save(it) } catch (x: Exception) { error = x.message; changed() }
        }
        e.optJSONArray("tun")?.let { MalhaService.open(app, it) }
        e.optJSONObject("reply")?.let { r ->
            val why = r.text("error")
            val v = if (r.isNull("ok")) null else r.get("ok")
            waits.remove(r.getLong("id"))
                ?.invoke(if (why != null) Result.failure(Exception(why)) else Result.success(v))
        }
        e.optJSONObject("chat")?.let { c ->
            val target = c.text("network")?.let { "n:$it" } ?: "p:${c.optString("peer")}"
            val m = Message(false, c.optString("name"), c.optString("text"))
            if (reading != target) {
                unread.add(target)
                if (c.optBoolean("notify")) MalhaService.notifyChat(app, target, m)
            }
            add(target, m)
        }
        e.text("closed")?.let { 
            session = 0
            view = JSONObject()
            error = it.ifEmpty { null }
            changed()
            MalhaService.sync(app)
        }
    }

    /** Trocar de Wi-Fi para dados não pode esperar a conexão antiga morrer. */
    private fun watchNetwork() {
        val changed = Runnable { if (power) ask("network_change") }
        val soon = { main.removeCallbacks(changed); main.postDelayed(changed, 500); Unit }
        app.getSystemService(ConnectivityManager::class.java)
            .registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) = soon()
                override fun onLost(network: Network) = soon()
                override fun onLinkPropertiesChanged(network: Network, p: LinkProperties) = soon()
            })
    }
}
