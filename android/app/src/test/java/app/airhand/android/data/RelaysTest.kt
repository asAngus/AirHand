package app.airhand.android.data

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RelaysTest {
    private val home = "home:4433"
    private val work = "work:4433"
    private val a = "ab".repeat(32)
    private val b = "12".repeat(32)

    @Test fun selectionAndTrustAreIndependentOfTheHost() {
        val old = Settings.parse(JSONObject().put("server", home).put("fingerprint", "")
            .put("trustedServer", home).put("trustedFp", a))
        assertEquals(home, old.selectedRelay.server)
        val added = old.withRelay(null, " $work ", "", " Work ")
        assertEquals(work, added.selectedRelay.server)
        assertEquals("Work", added.selectedRelay.label)
        assertEquals(old.primaryRelay, added.primaryRelay)
        assertEquals(JSONObject.NULL, added.selectedRelay.trustJson())

        val learned = added.withTrust(work, b)
        assertFalse(added.selectedRelay.needsRestart(learned.selectedRelay))
        assertEquals(learned, learned.withTrust(work, a))
        val renamed = learned.withRelay(work, work, "", "Office")
        assertFalse(learned.selectedRelay.needsRestart(renamed.selectedRelay))
        assertEquals(renamed, Settings.parse(renamed.toJson()))
        assertEquals(b, (renamed.selectedRelay.trustJson() as JSONObject).getString("fp"))
        assertEquals(a, (renamed.primaryRelay.trustJson() as JSONObject).getString("fp"))
        val switched = renamed.selectRelay(home)
        assertEquals(old.primaryRelay, switched.selectedRelay)
        assertEquals(renamed.selectedRelay, switched.selectRelay(work).selectedRelay)
        assertEquals(renamed, renamed.selectRelay("unknown:1"))
        val movedHost = renamed.withRelay(home, "new:4433", "")
        assertNull(movedHost.primaryRelay.remembered)
        assertEquals(renamed.selectedRelay, movedHost.selectedRelay)
        val reset = renamed.withRelay(work, work, "", forget = true)
        assertTrue(renamed.selectedRelay.needsRestart(reset.selectedRelay))
        assertNull(reset.selectedRelay.remembered)
        val pinned = renamed.withRelay(work, work, List(32) { "AB" }.joinToString(":"))
        assertEquals(a, pinned.selectedRelay.fingerprint)
        assertEquals(pinned, pinned.withTrust(work, b))
        assertEquals(JSONObject.NULL, pinned.selectedRelay.trustJson())
        val moved = renamed.withRelay(work, "[::1]:4433", "")
        assertEquals("[::1]:4433", moved.selectedRelay.server)
        assertNull(moved.selectedRelay.remembered)
        assertEquals(moved, moved.withTrust(work, b))
        val removed = moved.withoutRelay("[::1]:4433")
        assertEquals(old, removed)
        assertEquals(old, removed.withTrust("[::1]:4433", b))
    }

    @Test fun rejectDuplicateInvalidAndDamagedServers() {
        val settings = Settings(server = home).withRelay(null, work, "")
        for (address in listOf(" HOME:4433", "Work:4433", "r:0", "r:+80", "a b:1", "2001:db8::1:123", "no-port")) {
            assertEquals(settings, settings.withRelay(null, address, ""))
        }
        assertEquals(settings, settings.withRelay(home, work, ""))
        assertEquals(settings, settings.withRelay(work, home, ""))
        assertEquals(settings, settings.withRelay(null, "other:4433", "ab"))
        val damaged = settings.toJson().put("relays", JSONArray().put(Relay(work, remembered = "bad").toJson()))
        assertEquals(home, Settings.parse(damaged).selectedRelay.server)
        assertTrue(Settings.parse(damaged).relays.isEmpty())
    }

    @Test fun automaticSelectionPrefersOnlineButManualSelectionNeverCrossesServers() {
        val configured = Settings(server = home).withRelay(null, work, "")
        assertEquals(work, configured.preferredRelay { it == home }?.server)
        val auto = configured.selectAutomaticRelay()
        assertEquals(work, auto.preferredRelay { it == work }?.server)
        assertEquals(home, auto.preferredRelay { false }?.server)
        val paused = auto.withRelayEnabled(work, false)
        assertTrue(auto.relay(work)!!.needsRestart(paused.relay(work)))
        assertEquals(home, paused.preferredRelay { true }?.server)
        assertNull(paused.withRelayEnabled(home, false).preferredRelay { true })
    }

    @Test fun enabledServersPersistAndMayAllBePausedWithoutLosingSelectionOrDevices() {
        val configured = Settings(server = home, primaryName = "Home")
            .withRelay(null, work, "", "Work")
        val pausedWork = configured.withRelayEnabled(work, false)
        assertFalse(pausedWork.relay(work)!!.enabled)
        assertEquals(home, pausedWork.selectedRelay.server)
        val allPaused = pausedWork.withRelayEnabled(home, false)
        assertTrue(allPaused.enabledServers.isEmpty())
        assertFalse(Settings.parse(allPaused.toJson()).primaryEnabled)
        assertEquals("Home", Settings.parse(allPaused.toJson()).primaryName)
        assertFalse(Settings.parse(allPaused.toJson()).relay(work)!!.enabled)
        assertTrue(allPaused.selectRelay(work).enabledServers.isEmpty())
        val legacy = JSONObject(configured.toJson().toString()).apply { remove("autoServer"); put("selectedServer", work) }
        assertFalse(Settings.parse(legacy).autoServer)
        assertTrue(Settings.parse(JSONObject().put("server", home)).autoServer)
        assertTrue(Settings(server = "", primaryEnabled = true).enabledServers.isEmpty())
        assertEquals(0, JSONObject(Settings(server = "").exportRelays()).getJSONArray("servers").length())
    }

    @Test fun exportOmitsLearnedTrustAndImportPreservesItForUnpinnedAddresses() {
        val configured = Settings(server = home, fingerprint = "", trustedServer = home, trustedFp = a,
            primaryName = "Home").withRelay(null, work, "", "Work").withTrust(work, b)
        val exported = JSONObject(configured.exportRelays())
        val list = exported.getJSONArray("servers")
        assertEquals(2, list.length())
        assertFalse(exported.toString().contains("remembered"))
        assertFalse(exported.toString().contains(a))
        assertEquals("Home", list.getJSONObject(0).getString("name"))

        val validated = JSONArray()
            .put(JSONObject().put("address", home).put("name", "House").put("fingerprint", "").put("enabled", false))
            .put(JSONObject().put("address", work).put("name", "Office").put("fingerprint", "").put("enabled", true))
        val merged = configured.withImportedRelays(validated)
        assertEquals(a, merged.primaryRelay.remembered)
        assertEquals(b, merged.relay(work)?.remembered)
        assertFalse(merged.primaryEnabled)
        assertEquals("Office", merged.relay(work)?.name)
        val promoted = configured.withoutRelay(home)
        assertEquals(work, promoted.server)
        assertEquals("Work", promoted.primaryName)
        assertEquals(b, promoted.primaryRelay.remembered)
        assertTrue(promoted.relays.isEmpty())
    }

    @Test fun legacyDevicesAreMigratedOnceAndSameCodesNeverShareCredentialsOrPreferences() {
        val code = "123456"
        var file = """[{"code":"123456","hostKey":"key1","resume":"token1","alias":"Desk"}]"""
        val old = DeviceStore(home, file) { file = it }
        val homeId = deviceKey(home, code)
        val workId = deviceKey(work, code)
        val desk = old.get(homeId)!!
        assertEquals(home, desk.server)
        val store = DeviceStore(work, file) { file = it }
        assertNull(store.get(workId))
        store.connected(work, code, "Laptop", "macOS", "token2", "key2")
        store.rename(workId, "Office")
        store.setAutoPrivacy(workId, true)
        store.setAutoHostMute(workId, true)
        store.setSwapCtrlCommand(workId, true)
        store.connected(home, code, "", "", "renewed", null)
        val saved = DeviceStore(work, file) { file = it }
        assertEquals("renewed", saved.get(homeId)?.resume)
        assertEquals("key1", saved.get(homeId)?.hostKey)
        assertFalse(saved.get(homeId)!!.autoPrivacy)
        val laptop = saved.get(workId)!!
        assertEquals("Office", laptop.title())
        assertEquals("key2", laptop.hostKey)
        assertEquals("token2", laptop.resume)
        assertTrue(laptop.swapCtrlCommand && laptop.autoHostMute && laptop.autoPrivacy)
        saved.delete(homeId)
        assertNull(saved.get(homeId))
        saved.restore(desk)
        assertEquals(laptop, saved.get(workId))
        assertEquals(desk, saved.get(homeId))
    }

    @Test fun importedDevicesNeverOverwriteLocalCredentials() {
        var text = ""
        val store = DeviceStore(home, null) { text = it }
        store.connected(home, "123456", "Local", "Windows", "resume-local", "a".repeat(64))
        val imported = JSONArray().put(JSONObject()
            .put("server", home).put("code", "123456").put("name", "Imported")
            .put("alias", "Desk").put("hostOs", "macOS").put("hostKey", "b".repeat(64)))
            .put(JSONObject().put("server", work).put("code", "654321").put("name", "Office").put("hostOs", "Linux"))
        assertEquals(2, store.importDevices(imported))
        val local = store.get(deviceKey(home, "123456"))!!
        assertEquals("resume-local", local.resume)
        assertEquals("a".repeat(64), local.hostKey)
        assertEquals("Local", local.hostName)
        assertEquals("Office", store.get(deviceKey(work, "654321"))?.hostName)
        assertTrue(text.contains("654321"))
    }
}
