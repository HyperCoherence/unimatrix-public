package com.octagoninteractive.unimatrix.app

import android.Manifest
import android.app.Activity
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.core.app.NotificationManagerCompat
import app.tauri.PermissionState
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging

@InvokeArg
class TokenArgs {
  /** The user pressed Turn on: ask again while Android allows it, else open the App's notification settings. */
  var ask: Boolean = false
}

/** The App's native part asks this for the push token and for a tapped notification's Card. */
@TauriPlugin(permissions = [Permission(strings = [Manifest.permission.POST_NOTIFICATIONS], alias = "notifications")])
class PushPlugin(private val activity: Activity) : Plugin(activity) {
  private val settings = activity.getSharedPreferences("push", Context.MODE_PRIVATE)

  /**
   * The phone's push token, with whether notifications are allowed, or why there is no token. Android
   * asks the user once by itself; after that only Turn on asks again.
   */
  @Command
  fun token(invoke: Invoke) {
    val ask = invoke.parseArgs(TokenArgs::class.java).ask
    if (Build.VERSION.SDK_INT < 33 || getPermissionState("notifications") == PermissionState.GRANTED) {
      if (!allowed() && ask) openSettings()
      fetchToken(invoke)
    } else if (!settings.getBoolean("asked", false) || (ask && activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))) {
      settings.edit().putBoolean("asked", true).apply()
      requestPermissionForAlias("notifications", invoke, "answered")
    } else {
      // Android shows its prompt no more, so Turn on leads to the App's notification settings.
      if (ask) openSettings()
      fetchToken(invoke)
    }
  }

  @PermissionCallback
  private fun answered(invoke: Invoke) {
    fetchToken(invoke)
  }

  /** Whether a notification would show: allowed for the App, and its channel not switched off. */
  private fun allowed(): Boolean {
    if (!NotificationManagerCompat.from(activity).areNotificationsEnabled()) return false
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return true
    val channel = activity.getSystemService(NotificationManager::class.java).getNotificationChannel(Alerts.CHANNEL)
    return channel == null || channel.importance != NotificationManager.IMPORTANCE_NONE
  }

  private fun openSettings() {
    val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
    activity.startActivity(intent)
  }

  /** The token is fetched even while notifications are off, so the Task Hub holds it the moment they are on. */
  private fun fetchToken(invoke: Invoke) {
    Alerts.channel(activity)
    val answer = JSObject()
    answer.put("allowed", allowed())
    // A build without the Firebase project's google-services.json cannot be woken.
    if (FirebaseApp.getApps(activity).isEmpty()) {
      answer.put("error", "This build of the App has no push service.")
      invoke.resolve(answer)
      return
    }
    // Firebase 26 also offers register() with PushService.onRegistered. getToken() is the
    // long-standing way, still works, and can be tried without a Firebase project of one's own.
    @Suppress("DEPRECATION")
    FirebaseMessaging.getInstance().token
      .addOnSuccessListener { token ->
        answer.put("token", token)
        invoke.resolve(answer)
      }
      .addOnFailureListener { error ->
        answer.put("error", "The phone's push service gave no address: ${error.message ?: error.javaClass.simpleName}")
        invoke.resolve(answer)
      }
  }

  /** The Card whose notification was tapped, and what it was about, once. */
  @Command
  fun opened(invoke: Invoke) {
    val answer = JSObject()
    Alerts.takeOpened()?.let { (card, asking) ->
      answer.put("card", card)
      answer.put("asking", asking)
    }
    invoke.resolve(answer)
  }
}
