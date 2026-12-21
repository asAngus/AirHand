package app.airhand.android.data

import org.json.JSONArray
import org.json.JSONObject

/** 地址决定连接、证书和设备的归属，备注名只用于显示。 */
data class Relay(
    val server: String,
    val fingerprint: String = "",
    val name: String = "",
    val remembered: String? = null,
    val enabled: Boolean = true,
) {
    val label get() = name.ifBlank { server }

    fun trustJson(): Any = if (fingerprint.isBlank() && remembered != null) {
        JSONObject().put("server", server).put("fp", remembered)
    } else JSONObject.NULL

    fun toJson(): JSONObject = JSONObject().put("server", server).put("name", name)
        .put("fingerprint", fingerprint).put("remembered", remembered).put("enabled", enabled)

    /** 可复制到其它客户端，不包含首次连接时学习到的证书。 */
    fun exportJson(): JSONObject = JSONObject().put("address", server).put("name", name)
        .put("fingerprint", fingerprint).put("enabled", enabled)

    /** 改备注或首次记住证书不需要重连。 */
    fun needsRestart(next: Relay?) = next == null || enabled != next.enabled || server != next.server || fingerprint != next.fingerprint ||
        (remembered != null && remembered != next.remembered)

    companion object {
        const val MAX_EXTRA = 16
        const val MAX_NAME = 60

        fun validAddress(value: String): Boolean {
            val s = value.trim()
            val host = s.substringBeforeLast(':', "")
            val port = s.substringAfterLast(':')
            if (s.toByteArray().size > 512 || host.isEmpty() || host.any { it.isWhitespace() || it.isISOControl() }) return false
            if (port.any { it !in '0'..'9' } || (port.toIntOrNull() ?: 0) !in 1..65535) return false
            return host.startsWith("[") == host.endsWith("]") && (host.startsWith("[") || ':' !in host)
        }

        fun normalizeFp(value: String): String? {
            val hex = value.filterNot { it == ':' || it.isWhitespace() }.lowercase()
            return hex.takeIf { it.isEmpty() || it.length == 64 && it.all { c -> c in '0'..'9' || c in 'a'..'f' } }
        }

        fun parseList(array: JSONArray?, primary: String): List<Relay> = buildList {
            if (array == null) return@buildList
            for (i in 0 until minOf(array.length(), MAX_EXTRA)) {
                val o = array.optJSONObject(i) ?: continue
                val server = o.optString("server").trim()
                if (!validAddress(server) || server.equals(primary, true) || any { it.server.equals(server, true) }) continue
                val fp = normalizeFp(o.opt("fingerprint") as? String ?: continue) ?: continue
                // 损坏的信任记录不能当成“尚未连接过”。
                val learned = if (!o.has("remembered")) null else normalizeFp(o.optString("remembered"))?.ifEmpty { null } ?: continue
                add(Relay(server, fp, o.optString("name").trim().take(MAX_NAME), learned, o.optBoolean("enabled", true)))
            }
        }
    }
}

val Settings.primaryRelay get() = Relay(server, fingerprint, primaryName, remembered = learnedFp, enabled = primaryEnabled)
val Settings.servers get() = listOf(primaryRelay) + relays
val Settings.enabledServers get() = servers.filter { it.enabled && Relay.validAddress(it.server) }
val Settings.selectedRelay get() = servers.firstOrNull { it.server == selectedServer && it.enabled }
    ?: enabledServers.firstOrNull() ?: primaryRelay
fun Settings.relay(address: String) = if (address == server) primaryRelay else relays.firstOrNull { it.server == address }

/** 只有自动模式才允许按在线状态换中转，明确选中的地址离线时仍指向原地址。 */
fun Settings.preferredRelay(online: (String) -> Boolean): Relay? {
    val enabled = enabledServers
    if (!autoServer) return selectedRelay.takeIf { it in enabled }
    return enabled.firstOrNull { online(it.server) } ?: enabled.firstOrNull()
}

fun Settings.selectRelay(address: String) = when {
    address == server && primaryEnabled -> copy(selectedServer = "", autoServer = false)
    relays.any { it.server == address && it.enabled } -> copy(selectedServer = address, autoServer = false)
    else -> this
}

fun Settings.selectAutomaticRelay() = copy(autoServer = true, selectedServer = "")

/** 在最新的设置上合并修改，不能用打开对话框时的快照覆盖后来记住的证书。 */
fun Settings.withRelay(original: String?, address: String, fp: String, name: String = "", forget: Boolean = false,
                       enabled: Boolean = true): Settings {
    val old = original?.let { relay(it) ?: return this }
    val addr = old?.server?.takeIf { it.equals(address.trim(), true) } ?: address.trim()
    val pin = Relay.normalizeFp(fp) ?: return this
    if (!Relay.validAddress(addr) || servers.any { it.server != original && it.server.equals(addr, true) }) return this
    val learned = old?.remembered?.takeIf { !forget && addr == original && pin.isEmpty() && old.fingerprint.isBlank() }
    if (original == server) {
        return copy(server = addr, fingerprint = pin, trustedServer = if (learned == null) "" else addr,
            trustedFp = learned.orEmpty(), primaryEnabled = enabled, primaryName = name.trim().take(Relay.MAX_NAME))
    }
    val entry = Relay(addr, pin, name.trim().take(Relay.MAX_NAME), learned, enabled)
    if (old == null) {
        if (relays.size >= Relay.MAX_EXTRA) return this
        return if (enabled) copy(relays = relays + entry, selectedServer = addr, autoServer = false)
        else copy(relays = relays + entry)
    }
    return copy(
        relays = relays.map { if (it.server == original) entry else it },
        selectedServer = if (selectedServer == original) addr else selectedServer,
    )
}

fun Settings.withoutRelay(address: String): Settings {
    if (address != server) return copy(
        relays = relays.filterNot { it.server == address },
        selectedServer = if (selectedServer == address) "" else selectedServer,
        autoServer = autoServer || selectedServer == address,
    )
    val next = relays.firstOrNull() ?: return this
    return copy(
        server = next.server, fingerprint = next.fingerprint, primaryEnabled = next.enabled, primaryName = next.name,
        trustedServer = if (next.remembered == null) "" else next.server, trustedFp = next.remembered.orEmpty(),
        relays = relays.drop(1), selectedServer = selectedServer.takeUnless { it == next.server }.orEmpty(),
    )
}

fun Settings.withRelayEnabled(address: String, enabled: Boolean): Settings {
    return if (address == server) copy(
        primaryEnabled = enabled,
        selectedServer = if (!enabled && selectedServer.isEmpty()) enabledServers.firstOrNull { it.server != address }?.server.orEmpty() else selectedServer,
    ) else copy(
        relays = relays.map { if (it.server == address) it.copy(enabled = enabled) else it },
        selectedServer = if (!enabled && selectedServer == address) "" else selectedServer,
    )
}

fun Settings.exportRelays(): String = JSONObject().put("version", 1)
    .put("servers", JSONArray(servers.filter { Relay.validAddress(it.server) }.map(Relay::exportJson))).toString(2)

/** 应用 Rust 已校验、去重后的列表，同时保留同地址且未显式 pin 的学习证书。 */
fun Settings.withImportedRelays(items: JSONArray): Settings {
    val parsed = buildList {
        for (i in 0 until minOf(items.length(), Relay.MAX_EXTRA + 1)) {
            val o = items.optJSONObject(i) ?: continue
            val address = o.optString("address").trim()
            val fp = Relay.normalizeFp(o.optString("fingerprint")) ?: continue
            if (!Relay.validAddress(address)) continue
            val old = relay(address)
            add(Relay(address, fp, o.optString("name").trim().take(Relay.MAX_NAME),
                remembered = old?.remembered?.takeIf { fp.isEmpty() }, enabled = o.optBoolean("enabled", true)))
        }
    }
    if (parsed.isEmpty()) return this
    val primary = parsed.first()
    return copy(
        server = primary.server, fingerprint = primary.fingerprint, primaryEnabled = primary.enabled,
        primaryName = primary.name,
        trustedServer = if (primary.remembered == null) "" else primary.server,
        trustedFp = primary.remembered.orEmpty(), relays = parsed.drop(1),
        selectedServer = parsed.firstOrNull { it.server.equals(selectedRelay.server, true) && it.enabled }
            ?.server?.takeUnless { it == primary.server }.orEmpty(),
    )
}

fun Settings.withTrust(address: String, fp: String): Settings {
    val old = relay(address) ?: return this
    if (old.fingerprint.isNotBlank() || old.remembered != null) return this
    val learned = Relay.normalizeFp(fp)?.ifEmpty { null } ?: return this
    if (address == server) return copy(trustedServer = address, trustedFp = learned)
    return copy(relays = relays.map { if (it.server == address) it.copy(remembered = learned) else it })
}
