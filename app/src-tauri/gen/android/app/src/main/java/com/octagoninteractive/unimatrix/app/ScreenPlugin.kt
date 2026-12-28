package com.octagoninteractive.unimatrix.app

import android.app.Activity
import android.view.WindowManager
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class ScreenArgs {
  var on: Boolean = false
}

@TauriPlugin
class ScreenPlugin(private val activity: Activity) : Plugin(activity) {
  /**
   * Keeps the screen on while the user talks with an agent and waits for its answer. Android lets go
   * by itself when the App leaves the screen or the user locks the phone.
   */
  @Command
  fun awake(invoke: Invoke) {
    val on = invoke.parseArgs(ScreenArgs::class.java).on
    activity.runOnUiThread {
      if (on) activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
      else activity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
      invoke.resolve(JSObject())
    }
  }

  /** Gives a picture that is open the whole screen, and takes it back. */
  @Command
  fun fullScreen(invoke: Invoke) {
    val on = invoke.parseArgs(ScreenArgs::class.java).on
    activity.runOnUiThread {
      (activity as MainActivity).fullScreen(on)
      invoke.resolve(JSObject())
    }
  }
}
