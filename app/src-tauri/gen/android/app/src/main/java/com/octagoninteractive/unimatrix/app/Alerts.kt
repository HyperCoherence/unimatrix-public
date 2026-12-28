package com.octagoninteractive.unimatrix.app

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import org.json.JSONObject

/**
 * Notifications for a Card that needs its user. A machine seals the alert for
 * this App, and the push service only carries it, so it is opened here by the
 * App's Rust code with the App's own key.
 */
object Alerts {
  init {
    System.loadLibrary("unimatrix_app_lib")
  }

  /** Opens a sealed alert. JSON with the title, summary, text and Card, or null when it is not for this App. */
  @JvmStatic external fun open(dataDir: String, sealed: String): String?

  const val CHANNEL = "your-turn"
  const val TAG = "UniMatrix"
  private const val EXTRA_CARD = "unimatrix.card"
  private const val EXTRA_ASKING = "unimatrix.asking"

  /** True while the App is on screen, where the Board shows what changed. */
  @Volatile var foreground = false

  /** The Card a tapped notification opened, and what the notification was about, such as "secret". */
  @Volatile private var opened: Pair<String, String>? = null

  fun channel(context: Context) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
    val channel = NotificationChannel(CHANNEL, "Your turn", NotificationManager.IMPORTANCE_HIGH)
    channel.description = "A task is waiting for you"
    context.getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
  }

  fun show(context: Context, sealed: String) {
    if (foreground) { Log.i(TAG, "alert not shown: the App is on screen"); return }
    val json = open(context.dataDir.absolutePath, sealed)
    if (json == null) { Log.i(TAG, "alert not shown: it is not for this App, or too old"); return }
    if (Build.VERSION.SDK_INT >= 33 &&
      ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
    ) { Log.i(TAG, "alert not shown: notifications are not allowed"); return }
    val notice = JSONObject(json)
    val card = notice.getString("card")
    val text = notice.optString("text").ifEmpty { notice.getString("summary") }
    channel(context)
    val tap = Intent(context, MainActivity::class.java)
      .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
      .putExtra(EXTRA_CARD, card)
      .putExtra(EXTRA_ASKING, notice.optString("asking"))
    val opens = PendingIntent.getActivity(
      context, card.hashCode(), tap, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
    )
    // What a locked phone shows when its owner has asked Android to hide what notifications say:
    // whether a task is done, could not be finished, or waits for its owner, and nothing more.
    val hiddenTitle = when (notice.optString("asking")) {
      "done" -> "A task is done"
      "unfinished" -> "A task could not be finished"
      else -> "A task is waiting for you"
    }
    val hidden = NotificationCompat.Builder(context, CHANNEL)
      .setSmallIcon(R.drawable.ic_notification)
      .setColor(0xFF0071E3.toInt())
      .setContentTitle(hiddenTitle)
      .build()
    val notification = NotificationCompat.Builder(context, CHANNEL)
      .setSmallIcon(R.drawable.ic_notification)
      .setColor(0xFF0071E3.toInt())
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
      .setPublicVersion(hidden)
      .setContentTitle(notice.getString("title"))
      .setContentText(text)
      .setSubText(notice.getString("summary"))
      .setStyle(NotificationCompat.BigTextStyle().bigText(text))
      .setCategory(NotificationCompat.CATEGORY_MESSAGE)
      .setPriority(NotificationCompat.PRIORITY_HIGH)
      .setAutoCancel(true)
      .setContentIntent(opens)
      .build()
    // One notification per Card: a newer alert for it replaces the older one.
    NotificationManagerCompat.from(context).notify(card.hashCode(), notification)
    Log.i(TAG, "alert shown")
  }

  /** Remembers the Card a tapped notification opened, for the page to ask for. */
  fun tapped(intent: Intent?) {
    if (intent == null) return
    val card = intent.getStringExtra(EXTRA_CARD) ?: return
    opened = Pair(card, intent.getStringExtra(EXTRA_ASKING) ?: "")
  }

  fun takeOpened(): Pair<String, String>? {
    val tapped = opened
    opened = null
    return tapped
  }
}
