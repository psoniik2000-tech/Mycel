package org.mycel.app

/** Immutable Android channel defaults must not overwrite user or OS choices. */
internal object MessageChannels {
  const val LEGACY = "msg"
  const val ALERT = "msg-alerts"
  const val ALERT_V2 = "msg-alerts-v2"
  const val FLOATING = "msg-floating"
  const val FLOATING_V2 = "msg-floating-v2"
  const val WAKE = "msg-wake" // Existing server/FCM payloads refer to this exact ID.

  private const val BLOCKED = 0
  private const val DEFAULT = 3
  private const val HIGH = 4

  data class Existing(val id: String, val importance: Int, val sound: Boolean, val importanceChosen: Boolean, val soundChosen: Boolean) {
    fun mayRepair(api: Int) =
      api >= 30 && importance > BLOCKED && !importanceChosen && !soundChosen
    val audible: Boolean get() = importance >= DEFAULT && sound
  }

  // Visible OEM pushes carry no chat or message identity. Coalesce only
  // with the first immediate replacement, not with a late unrelated pull.
  fun replacesVisibleAlert(ageMs: Long, alreadyConsumed: Boolean, wake: Existing?): Boolean =
    !alreadyConsumed && ageMs in 0L..5_000L && wake?.id == WAKE && wake.audible

  // Return the first muted route actually in use. A silent overlay must not
  // be reported as working just because the main message channel is audible.
  fun quietRoute(primary: Existing, overlay: Existing?, wake: Existing?): String? = when {
    !primary.audible -> primary.id
    overlay != null && !overlay.audible -> overlay.id
    wake != null && !wake.audible -> wake.id
    else -> null
  }

  fun primary(api: Int, legacy: Existing?, alert: Existing?, current: Existing?): String {
    if (api < 26) return LEGACY
    if (current != null) return current.id
    // First resolve the category in use before this update. A customized or
    // blocked channel never gets replaced, even if its sound is currently off.
    val old = if (legacy != null && (!legacy.mayRepair(api) ||
      legacy.importance >= HIGH && legacy.sound)) legacy else alert
    if (old == null) return ALERT_V2
    return if (old.audible || !old.mayRepair(api)) old.id else ALERT_V2
  }

  fun floating(api: Int, primary: Existing, legacy: Existing?, current: Existing?): String? {
    if (primary.importance < DEFAULT) return null
    if (current != null) return current.id
    if (legacy == null) return FLOATING_V2
    // Don't turn a quiet profile into an audible one through the overlay, or
    // bypass a mute/importance choice made on the floating category itself.
    return if (primary.audible && !legacy.audible && legacy.mayRepair(api)) FLOATING_V2 else legacy.id
  }
}
