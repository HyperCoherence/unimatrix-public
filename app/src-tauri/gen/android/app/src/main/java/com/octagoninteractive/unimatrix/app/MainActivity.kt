package com.octagoninteractive.unimatrix.app

import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.view.View
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsCompat.Type
import androidx.core.view.WindowInsetsControllerCompat

class MainActivity : TauriActivity() {
  // Lets the App hear machines announce themselves on the Wi-Fi, which most
  // phones otherwise filter out. Held only while the App is on screen.
  private var nearby: WifiManager.MulticastLock? = null

  // What the page lies in, whose padding keeps it off the system bars and the keyboard.
  private lateinit var content: View

  // Whether a picture has the whole screen. An activity made anew starts with its bars.
  private var full = false
  private val hideAgain = Runnable { hideBars() }

  override fun onCreate(savedInstanceState: Bundle?) {
    // The App is always light, so the system bars always get dark icons.
    val bars = SystemBarStyle.light(Color.TRANSPARENT, Color.TRANSPARENT)
    enableEdgeToEdge(bars, bars)
    super.onCreate(savedInstanceState)
    // Started by tapping a notification: the page opens that Card.
    Alerts.tapped(intent)
    // Back from beside another app with a picture still open.
    addOnMultiWindowModeChangedListener { hideBars() }

    // The page sits between the system bars and above the keyboard on every
    // Android version. The strips around it show the page's own background.
    content = findViewById(android.R.id.content)
    content.setBackgroundColor(LIGHT)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      // Under a picture the page has the bars' room too, but not the camera's. The edges are picked here, as a hidden
      // bar still reports its size on Android 10 and older, and one swiped in for a moment must not move the page.
      val whole = full && !isInMultiWindowMode
      val edges = insets.getInsets(when {
        !whole -> Type.systemBars() or Type.displayCutout()
        Build.VERSION.SDK_INT >= 31 -> Type.displayCutout()
        else -> Type.navigationBars() or Type.displayCutout()
      })
      val keyboard = insets.getInsets(Type.ime())
      view.setPadding(edges.left, edges.top, edges.right, maxOf(edges.bottom, keyboard.bottom))
      if (!whole) view.removeCallbacks(hideAgain)
      // Asked one by one: together they count as visible only when both are.
      if (whole && Build.VERSION.SDK_INT >= 31 && (insets.isVisible(Type.statusBars()) || insets.isVisible(Type.navigationBars()))) {
        view.removeCallbacks(hideAgain)
        view.postDelayed(hideAgain, BARS_STAY_MS)
      }
      WindowInsetsCompat.CONSUMED
    }
  }

  /** On, the system bars go and all around the page is black, for a picture. Off, the bars and the light are back. */
  fun fullScreen(on: Boolean) {
    full = on
    content.setBackgroundColor(if (on) Color.BLACK else LIGHT)
    val bars = WindowCompat.getInsetsController(window, window.decorView)
    bars.isAppearanceLightStatusBars = !on
    bars.isAppearanceLightNavigationBars = !on
    if (on) {
      hideBars()
    } else {
      content.removeCallbacks(hideAgain)
      bars.show(Type.systemBars())
    }
    ViewCompat.requestApplyInsets(content)
  }

  /**
   * Hides the bars so that Back still works at the first swipe. On Android 12 and newer it does with the default behaviour,
   * under which bars swiped in stay until they are hidden again. Before that it does only while the navigation bar shows.
   * With no picture open, or beside another app, where the page keeps the bars' room, they stay.
   */
  private fun hideBars() {
    if (!full || isInMultiWindowMode) return
    val bars = WindowCompat.getInsetsController(window, window.decorView)
    if (Build.VERSION.SDK_INT >= 31) {
      bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_DEFAULT
      bars.hide(Type.systemBars())
    } else {
      bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
      bars.hide(Type.statusBars())
    }
  }

  // Back from another app, the phone's lock or the notification shade, which may have brought the bars with them.
  override fun onWindowFocusChanged(hasFocus: Boolean) {
    super.onWindowFocusChanged(hasFocus)
    if (hasFocus) hideBars()
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    Alerts.tapped(intent)
  }

  // While the App is on screen its Board shows what changed, so no notification is posted.
  override fun onResume() {
    super.onResume()
    Alerts.foreground = true
    if (nearby == null) {
      val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
      nearby = wifi?.createMulticastLock("unimatrix-nearby")?.apply {
        setReferenceCounted(false)
        acquire()
      }
    }
  }

  override fun onPause() {
    super.onPause()
    Alerts.foreground = false
    nearby?.release()
    nearby = null
  }

  private companion object {
    // The page's own background, around it.
    val LIGHT = Color.parseColor("#F5F5F7")
    // How long bars swiped in over a picture stay.
    const val BARS_STAY_MS = 3000L
  }
}
