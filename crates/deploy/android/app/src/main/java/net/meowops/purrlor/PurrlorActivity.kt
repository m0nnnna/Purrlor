package net.meowops.purrlor

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.system.Os
import android.view.View
import android.webkit.WebSettings
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import dev.dioxus.main.WryActivity
import org.json.JSONObject

/**
 * The app's one screen: the web view the Rust library draws into (wry), and everything Android that the screens
 * ask for. The two talk in JSON through the page (crates/app/web/android.js and src/android.rs).
 */
class PurrlorActivity : WryActivity() {
    /** Back is ours: see `back`. */
    override val handleBackNavigation = false

    private var web: WebView? = null
    /** The way to the page, once it listens. */
    private var page: JavaScriptReplyProxy? = null
    /** What it is still to be told. */
    private val waiting = mutableListOf<String>()
    /** A notification permission was asked for, and the key to register with after. */
    private var pushKey: String? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        current = this
        // Where the Rust side keeps its things, and what it is to know. Set before it starts.
        Os.setenv("PURRLOR_DATA", filesDir.path, true)
        Os.setenv("PURRLOR_CACHE", cacheDir.path, true)
        Os.setenv("PURRLOR_DEVICE", Build.MODEL, true)
        // The server the old app used (its Server.java), so that someone who updates only has to sign in.
        val before = getSharedPreferences("purrlor", MODE_PRIVATE).getString("host", null)
        Os.setenv("PURRLOR_SERVER", before ?: getString(R.string.defaultHost), true)
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        // Nothing under the bars, a cut-out or the keyboard.
        ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { view, insets ->
            val room = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
            view.setPadding(room.left, room.top, room.right, room.bottom)
            WindowInsetsCompat.CONSUMED
        }
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() = back()
        })
        addChangeServerShortcut()
        // Only the first time: after that the same intent is still the activity's own.
        if (savedInstanceState == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) take(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        take(intent)
    }

    /** What the app was opened with. */
    private fun take(intent: Intent) {
        if (intent.getBooleanExtra(EXTRA_CHANGE_SERVER, false)) return tell(JSONObject().put("change", true))
        intent.getStringExtra(Notifier.EXTRA_URL)?.let { if (it.startsWith("/")) tell(JSONObject().put("open", it)) }
        when (intent.action) {
            Intent.ACTION_VIEW -> {
                val link = intent.data ?: return
                if (link.scheme == "https" || link.scheme == "http") {
                    tell(JSONObject().put("link", link.toString()))
                } else if (link.scheme == "net.meowops.purrlor" && link.host == "signed-in") {
                    link.getQueryParameter("code")?.takeIf { it.matches(Regex("[A-Za-z0-9_-]{1,128}")) }?.let { tell(JSONObject().put("code", it)) }
                }
            }
            Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE -> {
                val sent = Intent(intent)
                Thread {
                    val share = try {
                        JSONObject().put("share", Files.shared(applicationContext, sent))
                    } catch (e: Exception) {
                        JSONObject().put("said", getString(R.string.notShared)).put("bad", true)
                    }
                    runOnUiThread { tell(share) }
                }.start()
            }
        }
    }

    private fun tell(news: JSONObject) {
        val text = news.toString()
        page?.postMessage(text) ?: waiting.add(text)
    }

    override fun onWebViewCreate(webView: WebView) {
        web = webView
        if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            // For the app's own page only: no other site's frame gets the object.
            WebViewCompat.addWebMessageListener(webView, "purrlorNative", setOf(PAGE)) { _, message, _, main, reply ->
                if (main) message.data?.let { heard(reply, it) }
            }
        }
        // After wry has set the view up.
        webView.post {
            // Only a debug build can be looked into from a computer.
            WebView.setWebContentsDebuggingEnabled(BuildConfig.DEBUG)
            webView.settings.apply {
                mediaPlaybackRequiresUserGesture = false
                allowFileAccess = false
                allowContentAccess = false
                builtInZoomControls = true
                displayZoomControls = false
                // Files and streams from the server, over https, into a page that is the app's own.
                mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            }
            webView.setDownloadListener { url, _, _, _, _ -> download(url, "") }
        }
    }

    /** What the page asks for. */
    private fun heard(reply: JavaScriptReplyProxy, text: String) {
        val asked = try {
            JSONObject(text)
        } catch (e: Exception) {
            return
        }
        when (asked.optString("do")) {
            "ready" -> {
                page = reply
                waiting.forEach { reply.postMessage(it) }
                waiting.clear()
                tellPush()
            }
            "open" -> open(asked.optString("url"))
            "bars" -> bars(asked.optString("colour"), asked.optBoolean("light"))
            "push" -> push(asked)
            "notify" -> asked.optJSONObject("notice")?.let { Notifier.show(this, it) }
            "unnotify" -> asked.optJSONArray("tags")?.let { tags -> Notifier.close(this, List(tags.length()) { tags.optString(it) }) }
            "call" -> CallService.update(this, asked.optBoolean("on"), asked.optBoolean("muted"), asked.optBoolean("camera"))
            "download" -> download(asked.optString("url"), asked.optString("name"))
            "save" -> Thread {
                try {
                    Files.save(applicationContext, asked.optString("path"), asked.optString("name"))
                } catch (e: Exception) {
                    runOnUiThread { tell(JSONObject().put("said", getString(R.string.notSaved)).put("bad", true)) }
                }
            }.start()
        }
    }

    private fun download(url: String, name: String) {
        if (Build.VERSION.SDK_INT < 29 && checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) != PackageManager.PERMISSION_GRANTED) {
            return requestPermissions(arrayOf(Manifest.permission.WRITE_EXTERNAL_STORAGE), REQUEST_STORAGE)
        }
        try {
            Files.download(this, url, name)
            tell(JSONObject().put("said", getString(R.string.saving)))
        } catch (e: Exception) {
            tell(JSONObject().put("said", getString(R.string.notSaved)).put("bad", true))
        }
    }

    /**
     * A link, in the browser. Not through a plain intent: for our own server's pages that would come straight back
     * to this app.
     */
    private fun open(url: String) {
        val link = Uri.parse(url)
        val intent = Intent(Intent.ACTION_VIEW, link).addCategory(Intent.CATEGORY_BROWSABLE)
        if (link.scheme == "https" || link.scheme == "http") {
            val any = Intent(Intent.ACTION_VIEW, Uri.fromParts(link.scheme, "", null)).addCategory(Intent.CATEGORY_BROWSABLE)
            val browser = packageManager.resolveActivity(any, PackageManager.MATCH_DEFAULT_ONLY)?.activityInfo?.packageName
            // "android" is the chooser, when there is no default.
            if (browser != null && browser != "android") intent.setPackage(browser) else intent.selector = any
        }
        try {
            startActivity(intent)
        } catch (e: ActivityNotFoundException) {
            tell(JSONObject().put("said", getString(R.string.noBrowser)).put("bad", true))
        }
    }

    private fun bars(colour: String, light: Boolean) {
        val parsed = try {
            Color.parseColor(colour)
        } catch (e: Exception) {
            return
        }
        window.setBackgroundDrawable(ColorDrawable(parsed))
        @Suppress("DEPRECATION")
        window.statusBarColor = parsed
        @Suppress("DEPRECATION")
        window.navigationBarColor = parsed
        WindowCompat.getInsetsController(window, window.decorView).apply {
            isAppearanceLightStatusBars = light
            isAppearanceLightNavigationBars = light
        }
    }

    private fun push(asked: JSONObject) {
        if (!asked.optBoolean("on")) {
            Push.setWanted(this, false)
            Push.unregister(applicationContext)
            if (asked.optBoolean("forget")) Notifier.closeAll(this)
            return tellPush()
        }
        Push.setWanted(this, true)
        pushKey = asked.optString("key").ifEmpty { null }
        // Android asks from 13 on, and only when the person has just turned them on.
        if (!Notifier.allowed(this) && Build.VERSION.SDK_INT >= 33 && asked.optBoolean("ask")) {
            return requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQUEST_NOTIFICATIONS)
        }
        Push.register(this, pushKey)
        tellPush()
    }

    private fun tellPush() {
        val state = when {
            !Notifier.allowed(this) -> if (Push.wanted(this)) "denied" else "off"
            Push.wanted(this) -> "on"
            else -> "off"
        }
        tell(JSONObject().put("push", JSONObject().put("state", state).put("distributor", Push.distributor(this))))
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == REQUEST_NOTIFICATIONS) {
            if (grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED) Push.register(this, pushKey)
            tellPush()
        }
    }

    override fun onResume() {
        super.onResume()
        // They may have changed it in the phone's settings, or installed an app that wakes us.
        if (page != null) tellPush()
    }

    /** Back closes what is on top, then goes back in the app, and from the top leaves it running. */
    private fun back() {
        val view = web ?: return leave()
        view.evaluateJavascript("!!window.purrlorBack?.()") { closed ->
            if (closed != "true") {
                if (view.canGoBack()) view.goBack() else leave()
            }
        }
    }

    private fun leave() {
        moveTaskToBack(true)
    }

    override fun onDestroy() {
        if (current === this) current = null
        val changing = isChangingConfigurations
        super.onDestroy()
        if (!changing) {
            // The Rust library can't be started a second time in the same process: the next screen gets a new one.
            stopService(Intent(this, CallService::class.java))
            android.os.Process.killProcess(android.os.Process.myPid())
        }
    }

    /** Long-pressing the app icon offers Change server. */
    private fun addChangeServerShortcut() {
        val intent = Intent(this, PurrlorActivity::class.java).setAction(Intent.ACTION_VIEW).putExtra(EXTRA_CHANGE_SERVER, true)
        val shortcut = ShortcutInfoCompat.Builder(this, "change-server")
            .setShortLabel(getString(R.string.changeServer))
            .setIcon(IconCompat.createWithResource(this, R.mipmap.ic_launcher))
            .setIntent(intent)
            .build()
        try {
            ShortcutManagerCompat.pushDynamicShortcut(this, shortcut)
        } catch (e: RuntimeException) {
            // A launcher without shortcuts, or too many.
        }
    }

    companion object {
        /** Where the app's own page comes from (dioxus). */
        private const val PAGE = "https://dioxus.index.html"
        private const val EXTRA_CHANGE_SERVER = "net.meowops.purrlor.CHANGE_SERVER"
        private const val REQUEST_NOTIFICATIONS = 71
        private const val REQUEST_STORAGE = 72

        private var current: PurrlorActivity? = null

        /** A button of the call's notification. */
        fun callAction(what: String) {
            current?.runOnUiThread { current?.tell(JSONObject().put("call", what)) }
        }
    }
}
