package com.malha.vpn

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import org.json.JSONArray

/** Quais aplicativos passam pela VPN. Fica fora do núcleo: só o Android tem isso. */
class Apps(context: Context) {
    private val prefs = context.getSharedPreferences("aplicativos", Context.MODE_PRIVATE)
    /** `todos`, `so` (só os escolhidos) ou `menos` (todos menos os escolhidos). */
    var mode: String
        get() = prefs.getString("modo", "todos")!!
        set(v) = prefs.edit().putString("modo", v).apply()
    var chosen: Set<String>
        get() = prefs.getStringSet("lista", emptySet())!!.toSet()
        set(v) = prefs.edit().putStringSet("lista", v).apply()
    /** Se a VPN estava ligada, para voltar depois de reiniciar o aparelho. */
    var on: Boolean
        get() = prefs.getBoolean("ligada", false)
        set(v) = prefs.edit().putBoolean("ligada", v).apply()
    /** Leva a busca de partidas em rede local para a VPN. */
    var lan: Boolean
        get() = prefs.getBoolean("lan", true)
        set(v) = prefs.edit().putBoolean("lan", v).apply()
}

/**
 * Mantém a VPN no ar e abre o adaptador quando o núcleo pede. Só as faixas das redes
 * virtuais passam por ela; o resto da internet segue o caminho normal.
 */
class MalhaService : VpnService() {
    override fun onCreate() {
        super.onCreate()
        running = this
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        foreground()
        Client.start(this)
        // "VPN sempre ativa", volta depois de o sistema matar o processo, ou reinício.
        if (intent?.action != ACTION_KEEP && !Client.wanted) {
            starting = true
            Client.ask("power", obj("on" to true)) { starting = false }
        }
        ips?.let { establish(it) }
        return START_STICKY
    }

    private fun foreground() {
        val n = status()
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SYSTEM_EXEMPTED)
        } else {
            startForeground(1, n)
        }
    }

    private fun status(): Notification {
        channel(this, "estado", "Estado da VPN", NotificationManager.IMPORTANCE_LOW)
        val on = Client.networks.sumOf { n ->
            n.optJSONArray("members").objects().count { it.optBoolean("online") }
        }
        val text = when {
            !Client.view.optBoolean("online") -> Client.t("Conectando…", "Connecting…")
            on == 0 -> Client.t("Ligada", "On")
            else -> Client.t("Ligada · $on online", "On · $on online")
        }
        return Notification.Builder(this, "estado").setSmallIcon(R.drawable.aviso)
            .setContentTitle("Malha VPN").setContentText(text).setOngoing(true)
            .setContentIntent(open(this, null)).build()
    }

    private fun establish(list: JSONArray) {
        val b = Builder().setSession("Malha VPN").setMtu(1400).setConfigureIntent(open(this, null))
        for (i in 0 until list.length()) {
            val ip = list.getJSONArray(i).getString(0)
            val prefix = list.getJSONArray(i).getInt(1)
            b.addAddress(ip, prefix)
            b.addRoute(network(ip, prefix), prefix)
        }
        val apps = Apps(this)
        if (apps.lan) runCatching { b.addRoute("255.255.255.255", 32) }
        // O próprio aplicativo fica de fora: é por ele que os pacotes cifrados saem.
        val each = { f: (String) -> Unit ->
            apps.chosen.forEach { try { f(it) } catch (_: PackageManager.NameNotFoundException) {} }
        }
        if (apps.mode == "so" && apps.chosen.isNotEmpty()) {
            each { if (it != packageName) b.addAllowedApplication(it) }
        } else {
            b.addDisallowedApplication(packageName)
            if (apps.mode == "menos") each { b.addDisallowedApplication(it) }
        }
        if (Build.VERSION.SDK_INT >= 29) b.setMetered(false)
        val fd = try { b.establish() } catch (e: Exception) { null }
        if (fd == null) {
            // Outra VPN tomou o lugar, ou a permissão foi retirada.
            Client.ask("power", obj("on" to false))
            return
        }
        // O descritor passa a ser do núcleo, que fecha o anterior.
        Client.ask("tun", obj("fd" to fd.detachFd()))
    }

    /** Outra VPN foi ligada, ou a pessoa desligou esta nas configurações do Android. */
    override fun onRevoke() {
        Client.ask("power", obj("on" to false))
        finish()
    }

    private fun finish() {
        ips = null
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        running = null
        super.onDestroy()
    }

    companion object {
        private const val ACTION_KEEP = "com.malha.vpn.MANTER"
        private var running: MalhaService? = null
        /** O pedido de ligar ainda não voltou do núcleo. */
        private var starting = false
        private var ips: JSONArray? = null

        /** Chamado depois do consentimento da pessoa (`VpnService.prepare`). */
        fun turnOn(c: Context) = c.startForegroundService(Intent(c, MalhaService::class.java))

        fun open(c: Context, list: JSONArray) {
            ips = list
            val s = running
            if (s != null) s.establish(list)
            else c.startForegroundService(Intent(c, MalhaService::class.java).setAction(ACTION_KEEP))
        }

        /** Refaz o adaptador com a escolha nova de aplicativos. */
        fun reopen() {
            val s = running ?: return
            ips?.let { s.establish(it) }
        }

        /** Acompanha o estado do núcleo. */
        fun sync(c: Context) {
            Apps(c).on = Client.wanted
            val s = running ?: return
            if (Client.wanted || starting) {
                c.getSystemService(NotificationManager::class.java).notify(1, s.status())
            } else if (!Client.power) {
                s.finish()
            }
        }

        fun notifyChat(c: Context, target: String, m: Message) {
            channel(c, "chat", "Mensagens", NotificationManager.IMPORTANCE_HIGH)
            val n = Notification.Builder(c, "chat").setSmallIcon(R.drawable.aviso)
                .setContentTitle(m.name).setContentText(m.text.take(200)).setAutoCancel(true)
                .setContentIntent(open(c, target)).build()
            c.getSystemService(NotificationManager::class.java).notify(target, 2, n)
        }

        private fun channel(c: Context, id: String, name: String, importance: Int) =
            c.getSystemService(NotificationManager::class.java)
                .createNotificationChannel(NotificationChannel(id, name, importance))

        private fun open(c: Context, chat: String?): PendingIntent {
            val i = Intent(c, MainActivity::class.java).putExtra("chat", chat)
            val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            return PendingIntent.getActivity(c, chat.hashCode(), i, flags)
        }

        /** Primeiro endereço da faixa: o Android recusa rotas com bits de aparelho. */
        fun network(ip: String, prefix: Int): String {
            val v = ip.split('.').fold(0L) { a, x -> (a shl 8) or x.toLong() }
            val n = if (prefix == 0) 0L else v and (0xffffffffL shl (32 - prefix) and 0xffffffffL)
            return listOf(24, 16, 8, 0).joinToString(".") { ((n shr it) and 255).toString() }
        }
    }
}

/** Volta a ligar depois de reiniciar o aparelho, se estava ligada. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(c: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        if (Apps(c).on && VpnService.prepare(c) == null) MalhaService.turnOn(c)
    }
}
