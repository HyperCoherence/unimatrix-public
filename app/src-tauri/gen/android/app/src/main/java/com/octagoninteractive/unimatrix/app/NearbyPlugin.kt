package com.octagoninteractive.unimatrix.app

import android.app.Activity
import android.content.Context
import android.os.Build
import app.tauri.PermissionState
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/**
 * Leave to reach the user's machines on the same Wi-Fi directly. From Android 17 the
 * user grants it. Without it the App reaches them through the Task Hub.
 */
@TauriPlugin(permissions = [Permission(strings = ["android.permission.ACCESS_LOCAL_NETWORK"], alias = "nearby")])
class NearbyPlugin(private val activity: Activity) : Plugin(activity) {
  private val settings = activity.getSharedPreferences("nearby", Context.MODE_PRIVATE)

  /** Whether the App may reach machines on the Wi-Fi. Android asks the user once. */
  @Command
  fun allow(invoke: Invoke) {
    if (Build.VERSION.SDK_INT < 37 || getPermissionState("nearby") == PermissionState.GRANTED) {
      answer(invoke, true)
    } else if (!settings.getBoolean("asked", false)) {
      settings.edit().putBoolean("asked", true).apply()
      requestPermissionForAlias("nearby", invoke, "answered")
    } else {
      answer(invoke, false)
    }
  }

  @PermissionCallback
  private fun answered(invoke: Invoke) {
    answer(invoke, getPermissionState("nearby") == PermissionState.GRANTED)
  }

  private fun answer(invoke: Invoke, allowed: Boolean) {
    val result = JSObject()
    result.put("allowed", allowed)
    invoke.resolve(result)
  }
}
