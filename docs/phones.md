# Phones (Android and iPhone)

The UniMatrix App runs on both **Android** and **iPhone** from the same Tauri codebase as desktop. On phones it adapts with a bottom tab bar, bottom-docked message composer, bottom sheets, and native Back-gesture support. On Android the system bars go while a picture is open, so it has the whole screen.

> [!NOTE]
> The Android App is on [Google Play](https://play.google.com/store/apps/details?id=com.octagoninteractive.unimatrix.app). The iPhone App is not out yet. For building mobile packages yourself, see [Building for Android and iPhone](building-phones.md).

## Pairing and security on mobile

- **Pairing as owner:** open **People → Pair my App** in the Bridge Service on your computer. Enter the 8-character code displayed by the App, or tap **Scan QR code** on your phone to scan the **Owner QR code**.
- **Biometric approval:** **Proceed**, **Allow**, **Always**, and enabling **Auto-approve** require the phone owner's fingerprint, face, or device screen lock before the App signs the instruction. A phone without a screen lock cannot authorize project changes.
- **Key storage:** the App's signing key and Task Hub token live in the **iPhone Keychain**, or in Android's app-private storage unreadable by other apps.
- **Sealed push alerts (Android):** when a conversation needs your attention (turn complete, question, plan ready for Proceed, or error), the machine seals a short notification for each paired phone. The Task Hub relays it via Firebase Cloud Messaging without reading it, and the phone unseals and displays it locally. Notifications are suppressed while the App is open.
- **iPhone platform notes:** push alerts on iPhone are not built yet (see [Building for Android and iPhone](building-phones.md#iphone-built-on-a-mac)), and iPhone connects through the Task Hub rather than local-network mDNS discovery (which requires Apple's multicast entitlement).

The Android project lives in `app/src-tauri/gen/android` and the Xcode project in `app/src-tauri/gen/apple`.

## Built-in demo mode

Tap **Try the demo** beneath the pairing code on Home (when no machine is paired) to explore UniMatrix immediately with sample machines, projects, and interactive simulated agents that ask questions, show plans for Proceed, request permissions, and handle queued messages.

- The demo lives in `app/ui/demo.js`, makes no network connections, signs nothing, and shows no real user data.
- Leave the demo at any time via **Settings → Demo → Leave**.
- You can also open `app/ui/index.html` directly in a desktop browser (after a build copies `dom.js` and `theme.css` alongside it) to try the demo locally.
