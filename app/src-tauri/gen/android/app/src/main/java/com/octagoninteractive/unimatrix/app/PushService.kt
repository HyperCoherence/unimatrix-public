package com.octagoninteractive.unimatrix.app

import android.util.Log
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage

/** Receives the sealed alerts Firebase carries, also while the App is closed. */
class PushService : FirebaseMessagingService() {
  override fun onMessageReceived(message: RemoteMessage) {
    // Said in the phone's log, without what the alert says, so a silent phone can be looked into.
    Log.i(Alerts.TAG, "alert arrived, priority ${message.priority} of ${message.originalPriority}")
    message.data["sealed"]?.let { Alerts.show(applicationContext, it) }
  }

  // The App gives the Task Hub its current token each time it starts.
  @Deprecated("Firebase 26 reports tokens to onRegistered as well")
  override fun onNewToken(token: String) {}
}
