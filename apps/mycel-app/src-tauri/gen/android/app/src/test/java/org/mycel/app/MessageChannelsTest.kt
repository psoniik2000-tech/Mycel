package org.mycel.app

import org.junit.Test

class MessageChannelsTest {
  private fun old(id: String, rank: Int = 4, sound: Boolean = true, importanceChosen: Boolean = false, soundChosen: Boolean = false) =
    MessageChannels.Existing(id, rank, sound, importanceChosen, soundChosen)

  @Test fun onlyTheFirstImmediateReplacementCoalescesWithAnAudibleWake() {
    val p = MessageChannels
    val wake = old(p.WAKE)
    check(p.replacesVisibleAlert(0, false, wake))
    check(p.replacesVisibleAlert(5_000, false, wake))
    check(!p.replacesVisibleAlert(5_001, false, wake))
    check(!p.replacesVisibleAlert(-1, false, wake))
    check(!p.replacesVisibleAlert(200, true, wake))
    check(!p.replacesVisibleAlert(200, false, null))
    check(!p.replacesVisibleAlert(200, false, old(p.ALERT_V2)))
    check(!p.replacesVisibleAlert(200, false, wake.copy(importance = 0)))
    check(!p.replacesVisibleAlert(200, false, wake.copy(importance = 2)))
    check(!p.replacesVisibleAlert(200, false, wake.copy(sound = false)))
  }

  @Test fun mutedRouteTargetsTheActualCategory() {
    val p = MessageChannels
    val primary = old(p.ALERT_V2)
    val floating = old(p.FLOATING_V2, rank = 3)
    val wake = old(p.WAKE)
    check(p.quietRoute(primary, floating, wake) == null)
    check(p.quietRoute(primary, null, wake) == null)
    check(p.quietRoute(primary, floating.copy(sound = false), wake) == p.FLOATING_V2)
    check(p.quietRoute(primary, old(p.FLOATING, rank = 2), wake) == p.FLOATING)
    check(p.quietRoute(primary, floating, wake.copy(importance = 0)) == p.WAKE)
    check(p.quietRoute(primary, null, wake.copy(sound = false)) == p.WAKE)
    check(p.quietRoute(primary.copy(sound = false), floating.copy(importance = 0), wake) == p.ALERT_V2)
    check(p.quietRoute(primary, floating.copy(sound = false), wake.copy(sound = false)) == p.FLOATING_V2)
  }

  @Test fun freshPrefersTheNewNativeCategories() {
    val p = MessageChannels
    check(p.primary(25, null, null, null) == p.LEGACY)
    check(p.primary(35, null, null, null) == p.ALERT_V2)
    check(p.floating(35, old(p.ALERT_V2), null, null) == p.FLOATING_V2)
    check(p.WAKE == "msg-wake")
  }

  @Test fun updateRepairsUntouchedDefaultsWithoutReplacingMute() {
    val p = MessageChannels
    val legacySilent = old(p.LEGACY, sound = false)
    val alertSilent = old(p.ALERT, sound = false)
    check(p.primary(35, legacySilent, alertSilent, null) == p.ALERT_V2)
    check(p.primary(35, legacySilent, old(p.ALERT), null) == p.ALERT)
    check(p.primary(35, old(p.LEGACY), alertSilent, null) == p.LEGACY)
    check(p.primary(35, old(p.LEGACY, rank = 3), old(p.ALERT), null) == p.ALERT)
    check(p.primary(35, null, alertSilent.copy(soundChosen = true), null) == p.ALERT)
    check(p.primary(35, old(p.LEGACY, rank = 0, sound = false), old(p.ALERT), null) == p.LEGACY)
    check(p.primary(35, null, old(p.ALERT, rank = 2, importanceChosen = true), null) == p.ALERT)
    check(p.primary(28, null, alertSilent, null) == p.ALERT)
    check(p.primary(35, null, alertSilent, old(p.ALERT_V2, 0, false)) == p.ALERT_V2)
  }

  @Test fun overlayUsesItsPerCategoryPolicyAndNeverReroutesAMutedPrimary() {
    val p = MessageChannels
    val audible = old(p.ALERT, rank = 3)
    val floatingSilent = old(p.FLOATING, rank = 3, sound = false)
    check(p.floating(35, audible, floatingSilent, null) == p.FLOATING_V2)
    check(p.floating(35, audible, floatingSilent.copy(soundChosen = true), null) == p.FLOATING)
    check(p.floating(35, audible, old(p.FLOATING, 0, false), null) == p.FLOATING)
    check(p.floating(35, audible.copy(importance = 0), floatingSilent, null) == null)
    check(p.floating(35, audible.copy(sound = false), floatingSilent, null) == p.FLOATING)
    check(p.floating(35, audible, floatingSilent, old(p.FLOATING_V2, 0, false)) == p.FLOATING_V2)
    check(p.floating(27, audible, floatingSilent, null) == p.FLOATING)
  }
}
