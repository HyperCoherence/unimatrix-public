package com.octagoninteractive.unimatrix.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Base64

/**
 * Debug builds only. Takes a sealed alert, in base64, the way PushService takes
 * one from Firebase:
 * `adb shell am broadcast -n com.octagoninteractive.unimatrix.app/.DebugAlertReceiver --es sealed64 <base64>`
 */
class DebugAlertReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    val sealed = intent.getStringExtra("sealed64")?.let { String(Base64.decode(it, Base64.DEFAULT)) } ?: return
    Alerts.show(context.applicationContext, sealed)
  }
}
