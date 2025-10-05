package com.template.shortcut

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast

/**
 * Minimal trampoline Activity for Android TV:
 * - Shows a themed splash window background (via manifest theme).
 * - Immediately dispatches a VIEW intent to the configured deep link.
 * - Finishes on the next UI tick so the splash has a chance to render at least one frame.
 */
class MainActivity : Activity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        try {
            val uri = Uri.parse(BuildConfig.DEEP_LINK_URL)
            val intent = Intent(Intent.ACTION_VIEW, uri)

            if (BuildConfig.TARGET_PACKAGE.isNotEmpty()) {
                // Hint the package to handle the deep link if the user configured one.
                intent.`package` = BuildConfig.TARGET_PACKAGE
            }


            // Prefer reusing an existing task/activity if the app supports it.


            intent.addFlags(

                Intent.FLAG_ACTIVITY_REORDER_TO_FRONT or
                    Intent.FLAG_ACTIVITY_SINGLE_TOP

            )


            startActivity(intent)

            // Important: finish on the next frame so the splash has time to draw.
            // Using decorView.post schedules finish() after the current traversal,
            // which gives the system a chance to render the splash window background.
            window?.decorView?.post { finish() }
                ?: run { finish() } // Fallback, though decorView should be non-null.
        } catch (e: Exception) {
            Toast.makeText(this, "Could not open link", Toast.LENGTH_LONG).show()
            // In error cases, finish immediately.
            finish()
        }
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        // Ensure trampoline stays stateless; finish again if we get re-activated.
        window?.decorView?.post { finish() } ?: finish()
    }
}
